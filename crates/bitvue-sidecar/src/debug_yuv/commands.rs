//! Wire-protocol command handlers for the debug-YUV subsystem -- load/unload the reference
//! session, mutate its offset/crop, and fetch the metrics/frame outputs `super::compare` computes.

use super::compare::{
    compute_all_metrics, compute_frame_metrics, find_first_diff, get_frame, FindFirstDiffError,
};
use super::{load, Crop, LoadParams};
use bitvue_engine::Core;
use bitvue_protocol::{FrameKind, Request, Response, WireError, WireErrorCode};
use std::sync::atomic::AtomicBool;

/// Failure to load isn't a wire-level error -- same "domain outcome vs RPC outcome" split
/// `open_stream`'s module-doc note describes: the call succeeded, `result.success` carries whether
/// the load itself worked, matching the frontend's `YuvDiffContext.loadFile` expectations.
pub fn load_debug_yuv(state: &crate::DebugYuvSlot, request: &Request) -> Response {
    let params: LoadParams = match crate::command_support::parse_params(request) {
        Ok(p) => p,
        Err(response) => return response,
    };
    match load(params) {
        Ok(session) => {
            let frame_count = session.frame_count;
            let frame_size = session.frame_size;
            *state.lock().unwrap() = Some(session);
            Response::success(
                request.id,
                serde_json::json!({
                    "success": true,
                    "frame_count": frame_count,
                    "frame_size": frame_size,
                    "error": null,
                }),
            )
        }
        Err(message) => Response::success(
            request.id,
            serde_json::json!({
                "success": false,
                "frame_count": 0,
                "frame_size": 0,
                "error": message,
            }),
        ),
    }
}

pub fn unload_debug_yuv(state: &crate::DebugYuvSlot, request: &Request) -> Response {
    *state.lock().unwrap() = None;
    Response::success(request.id, serde_json::json!({}))
}

pub fn no_debug_yuv_loaded(request_id: u32) -> Response {
    Response::failure(
        request_id,
        WireError {
            code: WireErrorCode::NotFound,
            message: "no debug YUV file loaded".to_string(),
            offset: None,
        },
    )
}

#[derive(serde::Deserialize)]
struct SetDebugYuvOffsetParams {
    offset: i64,
}

pub fn set_debug_yuv_offset(state: &crate::DebugYuvSlot, request: &Request) -> Response {
    let params: SetDebugYuvOffsetParams = match crate::command_support::parse_params(request) {
        Ok(p) => p,
        Err(response) => return response,
    };
    let mut guard = state.lock().unwrap();
    match guard.as_mut() {
        Some(session) => {
            session.picture_offset = params.offset;
            Response::success(request.id, serde_json::json!({}))
        }
        None => no_debug_yuv_loaded(request.id),
    }
}

#[derive(serde::Deserialize)]
struct SetDebugYuvCropParams {
    crop: Crop,
}

pub fn set_debug_yuv_crop(state: &crate::DebugYuvSlot, request: &Request) -> Response {
    let params: SetDebugYuvCropParams = match crate::command_support::parse_params(request) {
        Ok(p) => p,
        Err(response) => return response,
    };
    let mut guard = state.lock().unwrap();
    match guard.as_mut() {
        Some(session) => match params
            .crop
            .check(session.width, session.height, session.format)
        {
            Ok(()) => {
                session.crop = params.crop;
                Response::success(request.id, serde_json::json!({}))
            }
            // The crop in effect stays as it was.
            Err(message) => Response::failure(
                request.id,
                WireError {
                    code: WireErrorCode::InvalidRange,
                    message,
                    offset: None,
                },
            ),
        },
        None => no_debug_yuv_loaded(request.id),
    }
}

#[derive(serde::Deserialize)]
struct DebugYuvFrameIndexParams {
    frame_index: usize,
}

pub fn get_yuv_diff_metrics(
    core: &Core,
    state: &crate::DebugYuvSlot,
    request: &Request,
) -> Response {
    let params: DebugYuvFrameIndexParams = match crate::command_support::parse_params(request) {
        Ok(p) => p,
        Err(response) => return response,
    };
    let guard = state.lock().unwrap();
    let session = match guard.as_ref() {
        Some(s) => s,
        None => return no_debug_yuv_loaded(request.id),
    };
    match compute_frame_metrics(core, session, params.frame_index) {
        Ok(m) => Response::success(
            request.id,
            serde_json::json!({
                "frame_index": m.frame_index,
                "psnr_y": m.psnr_y,
                "psnr_u": m.psnr_u,
                "psnr_v": m.psnr_v,
                "psnr_avg": m.psnr_avg,
                "ssim_y": m.ssim_y,
                "max_diff_y": m.max_diff_y,
                "has_mismatch": m.has_mismatch,
            }),
        ),
        Err(message) => Response::failure(
            request.id,
            WireError {
                code: WireErrorCode::FrameNotFound,
                message,
                offset: None,
            },
        ),
    }
}

pub fn find_first_diff_frame(
    core: &Core,
    state: &crate::DebugYuvSlot,
    request: &Request,
    cancel_flag: &AtomicBool,
) -> Response {
    let guard = state.lock().unwrap();
    let session = match guard.as_ref() {
        Some(s) => s,
        None => return no_debug_yuv_loaded(request.id),
    };
    match find_first_diff(core, session, cancel_flag) {
        Ok((frame_index, total_checked)) => Response::success(
            request.id,
            serde_json::json!({
                "frame_index": frame_index,
                "total_checked": total_checked,
            }),
        ),
        Err(FindFirstDiffError::Cancelled) => Response::failure(
            request.id,
            WireError {
                code: WireErrorCode::Cancelled,
                message: "cancelled".to_string(),
                offset: None,
            },
        ),
        Err(FindFirstDiffError::Other(message)) => Response::failure(
            request.id,
            WireError {
                code: WireErrorCode::Internal,
                message,
                offset: None,
            },
        ),
    }
}

/// Whole-stream PSNR/SSIM: stream A decoded once against the loaded reference (#606). Per-frame
/// values plus `average_psnr`/`average_ssim`, the arithmetic mean of the per-frame `psnr_avg` /
/// `ssim_y` (a byte-identical frame counts as the 100 dB sentinel `compute_frame_metrics` clamps
/// to). `frame_count` is how many frames were compared -- fewer than the stream has when the
/// reference ran out first.
pub fn get_yuv_diff_metrics_all(
    core: &Core,
    state: &crate::DebugYuvSlot,
    request: &Request,
    cancel_flag: &AtomicBool,
) -> Response {
    let guard = state.lock().unwrap();
    let session = match guard.as_ref() {
        Some(s) => s,
        None => return no_debug_yuv_loaded(request.id),
    };
    match compute_all_metrics(core, session, cancel_flag) {
        Ok(all) => {
            let count = all.len();
            let mean = |f: fn(&super::compare::DiffMetrics) -> f64| -> Option<f64> {
                (count > 0).then(|| all.iter().map(f).sum::<f64>() / count as f64)
            };
            let average_psnr = mean(|m| m.psnr_avg);
            let average_ssim = mean(|m| m.ssim_y);
            let frames: Vec<_> = all
                .iter()
                .map(|m| {
                    serde_json::json!({
                        "frame_index": m.frame_index,
                        "psnr_y": m.psnr_y,
                        "psnr_u": m.psnr_u,
                        "psnr_v": m.psnr_v,
                        "psnr_avg": m.psnr_avg,
                        "ssim_y": m.ssim_y,
                        "max_diff_y": m.max_diff_y,
                        "has_mismatch": m.has_mismatch,
                    })
                })
                .collect();
            Response::success(
                request.id,
                serde_json::json!({
                    "frame_count": count,
                    "average_psnr": average_psnr,
                    "average_ssim": average_ssim,
                    "frames": frames,
                }),
            )
        }
        Err(FindFirstDiffError::Cancelled) => Response::failure(
            request.id,
            WireError {
                code: WireErrorCode::Cancelled,
                message: "cancelled".to_string(),
                offset: None,
            },
        ),
        Err(FindFirstDiffError::Other(message)) => Response::failure(
            request.id,
            WireError {
                code: WireErrorCode::Internal,
                message,
                offset: None,
            },
        ),
    }
}

#[derive(serde::Deserialize)]
struct GetDebugYuvFrameParams {
    frame_index: usize,
    mode: String,
    #[serde(default)]
    amplify: Option<u32>,
}

/// Data-plane command, same `Control` + `Data` two-frame pattern as `get_decoded_frame_yuv` --
/// see `get_frame` for how each of the four display modes is produced.
pub fn get_debug_yuv_frame(
    core: &Core,
    state: &crate::DebugYuvSlot,
    request: &Request,
) -> Vec<(FrameKind, Vec<u8>)> {
    let params: GetDebugYuvFrameParams = match crate::command_support::parse_params(request) {
        Ok(p) => p,
        Err(response) => return crate::command_support::single_control_frame(response),
    };
    let guard = state.lock().unwrap();
    let session = match guard.as_ref() {
        Some(s) => s,
        None => {
            return crate::command_support::single_control_frame(no_debug_yuv_loaded(request.id))
        }
    };
    match get_frame(
        core,
        session,
        params.frame_index,
        &params.mode,
        params.amplify,
    ) {
        Ok(frame) => frame.into_reply(request.id),
        Err(message) => crate::command_support::single_control_frame(Response::failure(
            request.id,
            WireError {
                code: WireErrorCode::FrameNotFound,
                message,
                offset: None,
            },
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{fresh_debug_yuv_state, open_real_fixture, write_i420_frame};
    use std::io::Write;

    #[test]
    fn load_debug_yuv_end_to_end_reports_real_frame_count() {
        let file = write_i420_frame(4, 4, &[9u8; 16], &[9u8; 4], &[9u8; 4]);
        let debug_yuv_state = fresh_debug_yuv_state();
        let response = load_debug_yuv(
            &debug_yuv_state,
            &Request {
                id: 300,
                method: "load_debug_yuv".to_string(),
                params: serde_json::json!({
                    "path": file.path().to_str().unwrap(),
                    "width": 4,
                    "height": 4,
                    "format": "i420",
                    "bitdepth": 8,
                }),
            },
        );
        assert!(response.ok, "expected ok response, got {response:?}");
        let result = response.result.unwrap();
        assert_eq!(result["success"], true);
        assert_eq!(result["frame_count"], 1);
        assert_eq!(result["frame_size"], 24);
        assert!(debug_yuv_state.lock().unwrap().is_some());
    }

    #[test]
    fn load_debug_yuv_bad_path_is_a_reported_failure_not_a_wire_error() {
        let debug_yuv_state = fresh_debug_yuv_state();
        let response = load_debug_yuv(
            &debug_yuv_state,
            &Request {
                id: 301,
                method: "load_debug_yuv".to_string(),
                params: serde_json::json!({
                    "path": "/nonexistent/does-not-exist.yuv",
                    "width": 4,
                    "height": 4,
                    "format": "i420",
                    "bitdepth": 8,
                }),
            },
        );
        // Same "domain outcome vs RPC outcome" split as open_stream -- the call itself succeeds,
        // result.success carries the real failure.
        assert!(response.ok, "expected ok response, got {response:?}");
        let result = response.result.unwrap();
        assert_eq!(result["success"], false);
        assert!(result["error"].as_str().unwrap().contains("cannot open"));
        assert!(debug_yuv_state.lock().unwrap().is_none());
    }

    #[test]
    fn unload_debug_yuv_clears_the_session() {
        let file = write_i420_frame(4, 4, &[0u8; 16], &[0u8; 4], &[0u8; 4]);
        let debug_yuv_state = fresh_debug_yuv_state();
        load_debug_yuv(
            &debug_yuv_state,
            &Request {
                id: 302,
                method: "load_debug_yuv".to_string(),
                params: serde_json::json!({
                    "path": file.path().to_str().unwrap(), "width": 4, "height": 4,
                    "format": "i420", "bitdepth": 8,
                }),
            },
        );
        assert!(debug_yuv_state.lock().unwrap().is_some());
        let response = unload_debug_yuv(
            &debug_yuv_state,
            &Request {
                id: 303,
                method: "unload_debug_yuv".to_string(),
                params: serde_json::json!({}),
            },
        );
        assert!(response.ok);
        assert!(debug_yuv_state.lock().unwrap().is_none());
    }

    #[test]
    fn set_debug_yuv_offset_and_crop_update_the_live_session() {
        let file = write_i420_frame(8, 8, &[0u8; 64], &[0u8; 16], &[0u8; 16]);
        let debug_yuv_state = fresh_debug_yuv_state();
        load_debug_yuv(
            &debug_yuv_state,
            &Request {
                id: 304,
                method: "load_debug_yuv".to_string(),
                params: serde_json::json!({
                    "path": file.path().to_str().unwrap(), "width": 8, "height": 8,
                    "format": "i420", "bitdepth": 8,
                }),
            },
        );

        let offset_response = set_debug_yuv_offset(
            &debug_yuv_state,
            &Request {
                id: 305,
                method: "set_debug_yuv_offset".to_string(),
                params: serde_json::json!({"offset": -3}),
            },
        );
        assert!(offset_response.ok);
        assert_eq!(
            debug_yuv_state
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .picture_offset,
            -3
        );

        let crop_response = set_debug_yuv_crop(
            &debug_yuv_state,
            &Request {
                id: 306,
                method: "set_debug_yuv_crop".to_string(),
                params: serde_json::json!({"crop": {"left": 2, "right": 0, "top": 0, "bottom": 0}}),
            },
        );
        assert!(crop_response.ok);
        assert_eq!(
            debug_yuv_state.lock().unwrap().as_ref().unwrap().crop.left,
            2
        );
    }

    #[test]
    fn set_debug_yuv_crop_that_leaves_nothing_is_rejected_and_the_crop_in_effect_stays() {
        let file = crate::test_support::write_i420_fixture(8, 8, &[0]);
        let debug_yuv_state = fresh_debug_yuv_state();
        let loaded = load_debug_yuv(
            &debug_yuv_state,
            &Request {
                id: 340,
                method: "load_debug_yuv".to_string(),
                params: serde_json::json!({
                    "path": file.path().to_str().unwrap(), "width": 8, "height": 8,
                    "format": "i420", "bitdepth": 8,
                }),
            },
        );
        assert_eq!(loaded.result.unwrap()["success"], true);
        let set = |l: u32, r: u32, t: u32, b: u32| {
            set_debug_yuv_crop(
                &debug_yuv_state,
                &Request {
                    id: 341,
                    method: "set_debug_yuv_crop".to_string(),
                    params: serde_json::json!({
                        "crop": {"left": l, "right": r, "top": t, "bottom": b}
                    }),
                },
            )
        };
        assert!(set(2, 5, 0, 7).ok, "one column and one row left");
        for (l, r, t, b) in [
            (4, 4, 0, 0),
            (0, 0, 8, 0),
            (0, 0, 2, 6),
            (u32::MAX, 1, 0, 0),
        ] {
            let response = set(l, r, t, b);
            assert!(!response.ok);
            let error = response.error.unwrap();
            assert_eq!(error.code, WireErrorCode::InvalidRange);
            assert_eq!(
                error.message,
                format!("crop L{l} R{r} T{t} B{b} leaves nothing of a 8x8 frame")
            );
        }
        // #740: a crop starting inside a chroma sample is refused the same way.
        for (l, t) in [(1, 0), (0, 1), (3, 2)] {
            let response = set(l, 0, t, 0);
            let error = response.error.unwrap();
            assert_eq!(error.code, WireErrorCode::InvalidRange);
            assert_eq!(
                error.message,
                format!("crop L{l} R0 T{t} B0 starts inside a 420 chroma sample: left must be a multiple of 2 and top of 2")
            );
        }
        let crop = debug_yuv_state.lock().unwrap().as_ref().unwrap().crop;
        assert_eq!((crop.left, crop.right, crop.top, crop.bottom), (2, 5, 0, 7));
    }

    #[test]
    fn set_debug_yuv_offset_without_a_loaded_session_is_not_found() {
        let debug_yuv_state = fresh_debug_yuv_state();
        let response = set_debug_yuv_offset(
            &debug_yuv_state,
            &Request {
                id: 307,
                method: "set_debug_yuv_offset".to_string(),
                params: serde_json::json!({"offset": 1}),
            },
        );
        assert!(!response.ok);
        assert_eq!(response.error.unwrap().code, WireErrorCode::NotFound);
    }

    #[test]
    fn get_debug_yuv_frame_reference_mode_end_to_end_returns_exact_bytes() {
        let y = (0u8..16).collect::<Vec<u8>>();
        let u = vec![50u8; 4];
        let v = vec![150u8; 4];
        let file = write_i420_frame(4, 4, &y, &u, &v);
        let debug_yuv_state = fresh_debug_yuv_state();
        load_debug_yuv(
            &debug_yuv_state,
            &Request {
                id: 310,
                method: "load_debug_yuv".to_string(),
                params: serde_json::json!({
                    "path": file.path().to_str().unwrap(), "width": 4, "height": 4,
                    "format": "i420", "bitdepth": 8,
                }),
            },
        );

        let core = Core::new(); // reference mode never touches stream A
        let frames = get_debug_yuv_frame(
            &core,
            &debug_yuv_state,
            &Request {
                id: 311,
                method: "get_debug_yuv_frame".to_string(),
                params: serde_json::json!({"frame_index": 0, "mode": "reference"}),
            },
        );
        assert_eq!(frames.len(), 2, "expected Control + Data frames");
        let ctrl: Response = serde_json::from_slice(&frames[0].1).unwrap();
        assert!(ctrl.ok, "expected ok response, got {ctrl:?}");
        let meta = ctrl.result.unwrap();
        assert_eq!(meta["width"], 4);
        assert_eq!(meta["height"], 4);
        assert_eq!(meta["y_len"], 16);
        assert_eq!(frames[1].1[..16], y[..]);
        assert_eq!(frames[1].1[16..20], u[..]);
        assert_eq!(frames[1].1[20..24], v[..]);
    }

    #[test]
    fn get_debug_yuv_frame_without_a_loaded_session_is_not_found() {
        let core = Core::new();
        let debug_yuv_state = fresh_debug_yuv_state();
        let frames = get_debug_yuv_frame(
            &core,
            &debug_yuv_state,
            &Request {
                id: 312,
                method: "get_debug_yuv_frame".to_string(),
                params: serde_json::json!({"frame_index": 0, "mode": "reference"}),
            },
        );
        assert_eq!(frames.len(), 1, "error path should not emit a Data frame");
        let response: Response = serde_json::from_slice(&frames[0].1).unwrap();
        assert!(!response.ok);
        assert_eq!(response.error.unwrap().code, WireErrorCode::NotFound);
    }

    /// End-to-end against the real AV1 fixture: builds a reference file from stream A's *actual*
    /// decoded frame 0 bytes, so "identical to what's already playing" is a real, independently
    /// reproducible fact rather than an assumption -- then confirms the diff/metrics path reports
    /// exactly that (no mismatch, nominally-infinite PSNR).
    fn load_reference_matching_real_fixture_frame_zero(
        core: &Core,
    ) -> (tempfile::NamedTempFile, u32, u32) {
        open_real_fixture(core, "A");
        let decode_request = Request {
            id: 320,
            method: "get_decoded_frame_yuv".to_string(),
            params: serde_json::json!({"stream": "A", "frame_index": 0}),
        };
        let decode_sessions = crate::decode_session::DecodeSessions::new();
        let frames = crate::commands::data_plane::get_decoded_frame_yuv(
            core,
            &decode_sessions,
            &decode_request,
            &std::sync::atomic::AtomicBool::new(false),
        );
        let ctrl: Response = serde_json::from_slice(&frames[0].1).unwrap();
        let meta = ctrl.result.unwrap();
        let width = meta["width"].as_u64().unwrap() as u32;
        let height = meta["height"].as_u64().unwrap() as u32;
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(&frames[1].1).unwrap();
        (file, width, height)
    }

    #[test]
    fn get_yuv_diff_metrics_identical_reference_reports_no_mismatch() {
        let core = Core::new();
        let (file, width, height) = load_reference_matching_real_fixture_frame_zero(&core);

        let debug_yuv_state = fresh_debug_yuv_state();
        load_debug_yuv(
            &debug_yuv_state,
            &Request {
                id: 321,
                method: "load_debug_yuv".to_string(),
                params: serde_json::json!({
                    "path": file.path().to_str().unwrap(), "width": width, "height": height,
                    "format": "i420", "bitdepth": 8,
                }),
            },
        );

        let response = get_yuv_diff_metrics(
            &core,
            &debug_yuv_state,
            &Request {
                id: 322,
                method: "get_yuv_diff_metrics".to_string(),
                params: serde_json::json!({"frame_index": 0}),
            },
        );
        assert!(response.ok, "expected ok response, got {response:?}");
        let result = response.result.unwrap();
        assert_eq!(result["has_mismatch"], false);
        assert_eq!(result["max_diff_y"], 0);
        assert!(
            result["psnr_avg"].as_f64().unwrap() > 90.0,
            "identical frames should report a very high (~infinite) PSNR, got {result:?}"
        );
    }

    #[test]
    fn get_yuv_diff_metrics_without_a_loaded_session_is_not_found() {
        let core = Core::new();
        let debug_yuv_state = fresh_debug_yuv_state();
        let response = get_yuv_diff_metrics(
            &core,
            &debug_yuv_state,
            &Request {
                id: 323,
                method: "get_yuv_diff_metrics".to_string(),
                params: serde_json::json!({"frame_index": 0}),
            },
        );
        assert!(!response.ok);
        assert_eq!(response.error.unwrap().code, WireErrorCode::NotFound);
    }

    #[test]
    fn get_debug_yuv_frame_diff_mode_flags_a_real_injected_mismatch() {
        let core = Core::new();
        let (file, width, height) = load_reference_matching_real_fixture_frame_zero(&core);

        // Corrupt one reference Y byte so decoded != reference at a known location.
        let mut bytes = std::fs::read(file.path()).unwrap();
        bytes[0] = bytes[0].wrapping_add(100);
        std::fs::write(file.path(), &bytes).unwrap();

        let debug_yuv_state = fresh_debug_yuv_state();
        load_debug_yuv(
            &debug_yuv_state,
            &Request {
                id: 330,
                method: "load_debug_yuv".to_string(),
                params: serde_json::json!({
                    "path": file.path().to_str().unwrap(), "width": width, "height": height,
                    "format": "i420", "bitdepth": 8,
                }),
            },
        );

        let metrics_response = get_yuv_diff_metrics(
            &core,
            &debug_yuv_state,
            &Request {
                id: 331,
                method: "get_yuv_diff_metrics".to_string(),
                params: serde_json::json!({"frame_index": 0}),
            },
        );
        let result = metrics_response.result.unwrap();
        assert_eq!(result["has_mismatch"], true);
        assert!(result["max_diff_y"].as_u64().unwrap() > 0);

        let frames = get_debug_yuv_frame(
            &core,
            &debug_yuv_state,
            &Request {
                id: 332,
                method: "get_debug_yuv_frame".to_string(),
                params: serde_json::json!({"frame_index": 0, "mode": "diff"}),
            },
        );
        assert_eq!(frames.len(), 2);
        let ctrl: Response = serde_json::from_slice(&frames[0].1).unwrap();
        assert!(ctrl.ok, "expected ok response, got {ctrl:?}");
        assert!(
            frames[1].1.iter().any(|&b| b != 0),
            "diff mode should show a non-zero delta somewhere given the injected mismatch"
        );
    }

    #[test]
    fn find_first_diff_frame_end_to_end_locates_the_injected_mismatch() {
        let core = Core::new();
        let (file, width, height) = load_reference_matching_real_fixture_frame_zero(&core);
        let mut bytes = std::fs::read(file.path()).unwrap();
        bytes[0] = bytes[0].wrapping_add(100);
        std::fs::write(file.path(), &bytes).unwrap();

        let debug_yuv_state = fresh_debug_yuv_state();
        load_debug_yuv(
            &debug_yuv_state,
            &Request {
                id: 340,
                method: "load_debug_yuv".to_string(),
                params: serde_json::json!({
                    "path": file.path().to_str().unwrap(), "width": width, "height": height,
                    "format": "i420", "bitdepth": 8,
                }),
            },
        );

        let response = find_first_diff_frame(
            &core,
            &debug_yuv_state,
            &Request {
                id: 341,
                method: "find_first_diff_frame".to_string(),
                params: serde_json::json!({}),
            },
            &AtomicBool::new(false),
        );
        assert!(response.ok, "expected ok response, got {response:?}");
        let result = response.result.unwrap();
        assert_eq!(
            result["frame_index"], 0,
            "the only reference frame -- and the only one with an injected mismatch -- is index 0"
        );
        assert_eq!(result["total_checked"], 1);
    }

    /// Real cancellation-checkpoint regression test for UIX-ASYNC-006: proves
    /// `find_first_diff_frame` actually stops (and reports `Cancelled`, not a silent success)
    /// instead of scanning to completion when its flag is already set. Before this fix, the
    /// worker thread only ever checked the flag once *before* calling the handler at all
    /// (`spawn_request`'s "cancelled before execution started" branch); this test exercises the
    /// handler's own mid-execution checkpoint directly, which didn't exist at all previously --
    /// the same fixture/mismatch setup as the "locates the injected mismatch" test above would
    /// have returned `frame_index: 0` regardless of cancellation with the old code.
    #[test]
    fn find_first_diff_frame_stops_early_when_already_cancelled() {
        let core = Core::new();
        let (file, width, height) = load_reference_matching_real_fixture_frame_zero(&core);
        let mut bytes = std::fs::read(file.path()).unwrap();
        bytes[0] = bytes[0].wrapping_add(100);
        std::fs::write(file.path(), &bytes).unwrap();

        let debug_yuv_state = fresh_debug_yuv_state();
        load_debug_yuv(
            &debug_yuv_state,
            &Request {
                id: 350,
                method: "load_debug_yuv".to_string(),
                params: serde_json::json!({
                    "path": file.path().to_str().unwrap(), "width": width, "height": height,
                    "format": "i420", "bitdepth": 8,
                }),
            },
        );

        let response = find_first_diff_frame(
            &core,
            &debug_yuv_state,
            &Request {
                id: 351,
                method: "find_first_diff_frame".to_string(),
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

    #[test]
    fn find_first_diff_frame_without_a_loaded_session_is_not_found() {
        let core = Core::new();
        let debug_yuv_state = fresh_debug_yuv_state();
        let response = find_first_diff_frame(
            &core,
            &debug_yuv_state,
            &Request {
                id: 342,
                method: "find_first_diff_frame".to_string(),
                params: serde_json::json!({}),
            },
            &AtomicBool::new(false),
        );
        assert!(!response.ok);
        assert_eq!(response.error.unwrap().code, WireErrorCode::NotFound);
    }
    /// A reference YUV holding every frame stream A decodes to (the fixture decoded through the
    /// same path the single-frame commands use), so a whole-stream comparison against it is a
    /// reproducible "identical" case. Returns (file, width, height, frame_count).
    fn load_reference_matching_every_real_fixture_frame(
        core: &Core,
    ) -> (tempfile::NamedTempFile, u32, u32, usize) {
        load_reference_matching_every_frame_of(core, crate::test_support::AV1_IVF_FIXTURE)
    }

    /// `load_reference_matching_every_real_fixture_frame` with `stream` opened as stream A.
    fn load_reference_matching_every_frame_of(
        core: &Core,
        stream: &[u8],
    ) -> (tempfile::NamedTempFile, u32, u32, usize) {
        crate::test_support::open_fixture_bytes(core, "A", stream);
        let decode_sessions = crate::decode_session::DecodeSessions::new();
        let mut file = tempfile::NamedTempFile::new().unwrap();
        let (mut width, mut height, mut count) = (0u32, 0u32, 0usize);
        loop {
            let frames = crate::commands::data_plane::get_decoded_frame_yuv(
                core,
                &decode_sessions,
                &Request {
                    id: 360,
                    method: "get_decoded_frame_yuv".to_string(),
                    params: serde_json::json!({"stream": "A", "frame_index": count}),
                },
                &AtomicBool::new(false),
            );
            let ctrl: Response = serde_json::from_slice(&frames[0].1).unwrap();
            if !ctrl.ok || frames.len() < 2 {
                break;
            }
            let meta = ctrl.result.unwrap();
            width = meta["width"].as_u64().unwrap() as u32;
            height = meta["height"].as_u64().unwrap() as u32;
            file.write_all(&frames[1].1).unwrap();
            count += 1;
        }
        assert!(
            count > 1,
            "the fixture must have several frames for this test"
        );
        (file, width, height, count)
    }

    fn load_i420_reference(file: &std::path::Path, width: u32, height: u32) -> crate::DebugYuvSlot {
        let state = fresh_debug_yuv_state();
        let response = load_debug_yuv(
            &state,
            &Request {
                id: 361,
                method: "load_debug_yuv".to_string(),
                params: serde_json::json!({
                    "path": file.to_str().unwrap(), "width": width, "height": height,
                    "format": "i420", "bitdepth": 8,
                }),
            },
        );
        assert_eq!(response.result.unwrap()["success"], true);
        state
    }

    fn metrics_all(core: &Core, state: &crate::DebugYuvSlot, cancel: &AtomicBool) -> Response {
        get_yuv_diff_metrics_all(
            core,
            state,
            &Request {
                id: 362,
                method: "get_yuv_diff_metrics_all".to_string(),
                params: serde_json::json!({}),
            },
            cancel,
        )
    }

    #[test]
    fn get_yuv_diff_metrics_all_covers_every_frame_and_flags_the_corrupted_one() {
        let core = Core::new();
        let (file, width, height, count) = load_reference_matching_every_frame_of(
            &core,
            &crate::test_support::fixture_first_packets(6),
        );
        let state = load_i420_reference(file.path(), width, height);

        // Identical reference: every frame compared, none mismatched, mean at the 100 dB sentinel
        let result = metrics_all(&core, &state, &AtomicBool::new(false))
            .result
            .unwrap();
        assert_eq!(result["frame_count"], count);
        let frames = result["frames"].as_array().unwrap();
        assert_eq!(frames.len(), count);
        assert!(frames.iter().all(|f| f["has_mismatch"] == false));
        assert_eq!(result["average_psnr"], 100.0);
        assert_eq!(result["average_ssim"], 1.0);

        // Corrupt the first luma byte of frame 1 in the reference: only that frame changes
        let frame_bytes = (width * height * 3 / 2) as usize;
        let mut bytes = std::fs::read(file.path()).unwrap();
        bytes[frame_bytes] = bytes[frame_bytes].wrapping_add(100);
        std::fs::write(file.path(), &bytes).unwrap();
        let state = load_i420_reference(file.path(), width, height);
        let result = metrics_all(&core, &state, &AtomicBool::new(false))
            .result
            .unwrap();
        let frames = result["frames"].as_array().unwrap();
        for (i, f) in frames.iter().enumerate() {
            assert_eq!(f["frame_index"], i);
            assert_eq!(f["has_mismatch"], i == 1, "only frame 1 was corrupted");
        }
        assert!(frames[1]["psnr_avg"].as_f64().unwrap() < 100.0);
        assert!(result["average_psnr"].as_f64().unwrap() < 100.0);
    }

    #[test]
    fn get_yuv_diff_metrics_all_returns_each_frame_once_in_decode_order() {
        // Each frame appears exactly once, in decode order. (That the stream is decoded in a single
        // pass is by construction: `for_each_decoded_frame` is the only decode loop here.)
        let core = Core::new();
        let (file, width, height, count) = load_reference_matching_every_real_fixture_frame(&core);
        let state = load_i420_reference(file.path(), width, height);
        let guard = state.lock().unwrap();
        let session = guard.as_ref().unwrap();
        let all = compute_all_metrics(&core, session, &AtomicBool::new(false)).unwrap();
        let indices: Vec<usize> = all.iter().map(|m| m.frame_index).collect();
        assert_eq!(indices, (0..count).collect::<Vec<_>>());
    }

    #[test]
    fn get_yuv_diff_metrics_all_stops_when_the_reference_has_fewer_frames() {
        let core = Core::new();
        let (file, width, height, count) = load_reference_matching_every_real_fixture_frame(&core);
        let frame_bytes = (width * height * 3 / 2) as usize;
        let mut bytes = std::fs::read(file.path()).unwrap();
        bytes.truncate(frame_bytes * 2);
        std::fs::write(file.path(), &bytes).unwrap();
        let state = load_i420_reference(file.path(), width, height);
        let result = metrics_all(&core, &state, &AtomicBool::new(false))
            .result
            .unwrap();
        assert!(count > 2);
        assert_eq!(result["frame_count"], 2);
    }

    #[test]
    fn get_yuv_diff_metrics_all_reports_cancelled_and_not_found() {
        let core = Core::new();
        let (file, width, height, _) = load_reference_matching_every_real_fixture_frame(&core);
        let state = load_i420_reference(file.path(), width, height);
        let cancelled = metrics_all(&core, &state, &AtomicBool::new(true));
        assert!(!cancelled.ok);
        assert_eq!(cancelled.error.unwrap().code, WireErrorCode::Cancelled);

        let none = fresh_debug_yuv_state();
        let missing = metrics_all(&core, &none, &AtomicBool::new(false));
        assert!(!missing.ok);
        assert_eq!(missing.error.unwrap().code, WireErrorCode::NotFound);
    }

    fn req(id: u32, method: &str, params: serde_json::Value) -> Request {
        Request {
            id,
            method: method.to_string(),
            params,
        }
    }

    /// The only control frame of a data-plane reply that carries no data.
    fn lone_control(frames: Vec<(FrameKind, Vec<u8>)>) -> Response {
        assert_eq!(frames.len(), 1, "an error reply has no Data frame");
        assert_eq!(frames[0].0, FrameKind::Control);
        serde_json::from_slice(&frames[0].1).unwrap()
    }

    fn wire_error(response: Response) -> (u32, WireErrorCode, String) {
        assert!(!response.ok, "expected a failure, got {response:?}");
        let error = response.error.unwrap();
        (response.id, error.code, error.message)
    }

    fn frame(
        core: &Core,
        state: &crate::DebugYuvSlot,
        params: serde_json::Value,
    ) -> Vec<(FrameKind, Vec<u8>)> {
        get_debug_yuv_frame(core, state, &req(400, "get_debug_yuv_frame", params))
    }

    /// Equivalence class "no session": every command that needs one answers with the same
    /// NOT_FOUND message under its own request id, and `get_debug_yuv_frame` sends it as a lone
    /// control frame. Unloading with nothing loaded is not an error.
    #[test]
    fn every_command_without_a_session_is_the_same_not_found() {
        let core = Core::new();
        let state = fresh_debug_yuv_state();
        let not_found = |id| {
            (
                id,
                WireErrorCode::NotFound,
                "no debug YUV file loaded".to_string(),
            )
        };
        let no = AtomicBool::new(false);
        assert_eq!(
            wire_error(set_debug_yuv_offset(
                &state,
                &req(
                    401,
                    "set_debug_yuv_offset",
                    serde_json::json!({"offset": 0})
                )
            )),
            not_found(401)
        );
        let zero_crop = serde_json::json!({"crop": {"left": 0, "right": 0, "top": 0, "bottom": 0}});
        assert_eq!(
            wire_error(set_debug_yuv_crop(
                &state,
                &req(402, "set_debug_yuv_crop", zero_crop)
            )),
            not_found(402)
        );
        assert_eq!(
            wire_error(get_yuv_diff_metrics(
                &core,
                &state,
                &req(
                    403,
                    "get_yuv_diff_metrics",
                    serde_json::json!({"frame_index": 0})
                )
            )),
            not_found(403)
        );
        assert_eq!(
            wire_error(find_first_diff_frame(
                &core,
                &state,
                &req(404, "find_first_diff_frame", serde_json::json!({})),
                &no
            )),
            not_found(404)
        );
        assert_eq!(
            wire_error(get_yuv_diff_metrics_all(
                &core,
                &state,
                &req(405, "get_yuv_diff_metrics_all", serde_json::json!({})),
                &no
            )),
            not_found(405)
        );
        for mode in ["decoded", "reference", "diff", "amplified"] {
            let reply = get_debug_yuv_frame(
                &core,
                &state,
                &req(
                    406,
                    "get_debug_yuv_frame",
                    serde_json::json!({"frame_index": 0, "mode": mode}),
                ),
            );
            assert_eq!(wire_error(lone_control(reply)), not_found(406), "{mode}");
        }
        let unloaded =
            unload_debug_yuv(&state, &req(407, "unload_debug_yuv", serde_json::json!({})));
        assert!(unloaded.ok);
        assert_eq!(unloaded.id, 407);
        assert_eq!(unloaded.result.unwrap(), serde_json::json!({}));
        assert!(state.lock().unwrap().is_none());
    }

    /// Params of the wrong shape are INVALID_DATA under the request's id -- checked before the
    /// session, so the answer is the same whether or not one is loaded -- and a refused offset or
    /// crop leaves the session as it was.
    #[test]
    fn malformed_params_are_invalid_data_and_change_nothing() {
        let core = Core::new();
        let file = crate::test_support::write_i420_fixture(4, 4, &[0]);
        let loaded = load_i420_reference(file.path(), 4, 4);
        {
            let mut guard = loaded.lock().unwrap();
            let session = guard.as_mut().unwrap();
            session.picture_offset = 1;
            session.crop.right = 1;
        }
        let path = file.path().to_str().unwrap();
        let load_params = [
            serde_json::json!({}),
            serde_json::json!({"path": path, "width": "4", "height": 4, "format": "i420", "bitdepth": 8}),
            serde_json::json!({"path": path, "width": -4, "height": 4, "format": "i420", "bitdepth": 8}),
            serde_json::json!({"path": path, "width": 4, "height": 4, "format": "I420", "bitdepth": 8}),
            serde_json::json!({"path": path, "width": 4, "height": 4, "format": "yuv420p", "bitdepth": 8}),
            serde_json::json!({"path": path, "width": 4, "height": 4, "format": "i420", "bitdepth": 256}),
            serde_json::json!({"path": path, "width": 4, "height": 4, "format": "i420", "bitdepth": 8, "picture_offset": 0.5}),
            serde_json::json!({"path": path, "width": 4, "height": 4, "format": "i420", "bitdepth": 8, "crop": {"left": 0}}),
            serde_json::json!({"path": 7, "width": 4, "height": 4, "format": "i420", "bitdepth": 8}),
        ];
        let offset_params = [
            serde_json::json!({}),
            serde_json::json!({"offset": null}),
            serde_json::json!({"offset": "1"}),
            serde_json::json!({"offset": 1.5}),
            serde_json::json!({"offset": 9_223_372_036_854_775_808u64}),
        ];
        let crop_params = [
            serde_json::json!({}),
            serde_json::json!({"crop": null}),
            serde_json::json!({"crop": {"left": 0, "right": 0, "top": 0}}),
            serde_json::json!({"crop": {"left": -2, "right": 0, "top": 0, "bottom": 0}}),
            serde_json::json!({"crop": {"left": 4_294_967_296u64, "right": 0, "top": 0, "bottom": 0}}),
        ];
        let index_params = [
            serde_json::json!({}),
            serde_json::json!({"frame_index": -1}),
            serde_json::json!({"frame_index": "0"}),
            serde_json::json!({"frame_index": 0.5}),
        ];
        let frame_params = [
            serde_json::json!({"frame_index": 0}),
            serde_json::json!({"mode": "reference"}),
            serde_json::json!({"frame_index": 0, "mode": 3}),
            serde_json::json!({"frame_index": 0, "mode": "diff", "amplify": -1}),
            serde_json::json!({"frame_index": 0, "mode": "diff", "amplify": "8"}),
            serde_json::json!({"frame_index": 0, "mode": "amplified", "amplify": 4_294_967_296u64}),
            // usize::MAX + 1: a JSON number past u64 is not an index.
            serde_json::from_str(r#"{"frame_index": 18446744073709551616, "mode": "reference"}"#)
                .unwrap(),
        ];
        for state in [fresh_debug_yuv_state(), loaded.clone()] {
            let invalid = |response: Response, id: u32| {
                let (got_id, code, _) = wire_error(response);
                assert_eq!((got_id, code), (id, WireErrorCode::InvalidData));
            };
            for params in &load_params {
                invalid(
                    load_debug_yuv(&state, &req(410, "load_debug_yuv", params.clone())),
                    410,
                );
            }
            for params in &offset_params {
                invalid(
                    set_debug_yuv_offset(&state, &req(411, "set_debug_yuv_offset", params.clone())),
                    411,
                );
            }
            for params in &crop_params {
                invalid(
                    set_debug_yuv_crop(&state, &req(412, "set_debug_yuv_crop", params.clone())),
                    412,
                );
            }
            for params in &index_params {
                invalid(
                    get_yuv_diff_metrics(
                        &core,
                        &state,
                        &req(413, "get_yuv_diff_metrics", params.clone()),
                    ),
                    413,
                );
            }
            for params in &frame_params {
                let reply = get_debug_yuv_frame(
                    &core,
                    &state,
                    &req(414, "get_debug_yuv_frame", params.clone()),
                );
                invalid(lone_control(reply), 414);
            }
        }
        let guard = loaded.lock().unwrap();
        let session = guard.as_ref().unwrap();
        assert_eq!(session.picture_offset, 1);
        assert_eq!(
            (
                session.crop.left,
                session.crop.right,
                session.crop.top,
                session.crop.bottom
            ),
            (0, 1, 0, 0)
        );
        assert_eq!((session.width, session.frame_count), (4, 1));
    }

    /// A load that fails is a `success: false` result with zeroed sizes and keeps the session in
    /// effect; a load that works replaces it outright, taking the offset and crop it was given.
    #[test]
    fn a_failed_load_keeps_the_session_and_a_good_one_replaces_it() {
        let state = fresh_debug_yuv_state();
        let first = crate::test_support::write_i420_fixture(4, 4, &[1, 2]);
        let load = |params: serde_json::Value| {
            let response = load_debug_yuv(&state, &req(420, "load_debug_yuv", params));
            assert!(
                response.ok,
                "a load outcome is never a wire error: {response:?}"
            );
            assert_eq!(response.id, 420);
            response.result.unwrap()
        };
        let first_path = first.path().to_str().unwrap().to_string();
        assert_eq!(
            load(serde_json::json!({
                "path": first_path, "width": 4, "height": 4, "format": "i420", "bitdepth": 8,
            })),
            serde_json::json!({"success": true, "frame_count": 2, "frame_size": 24, "error": null})
        );

        let missing = "/nonexistent/bitvue-debug-yuv-commands.yuv";
        let failed = load(serde_json::json!({
            "path": missing, "width": 4, "height": 4, "format": "i420", "bitdepth": 8,
        }));
        assert_eq!(failed["success"], false);
        assert_eq!(failed["frame_count"], 0);
        assert_eq!(failed["frame_size"], 0);
        assert!(
            failed["error"]
                .as_str()
                .unwrap()
                .starts_with(&format!("cannot open {missing}: ")),
            "{failed}"
        );
        assert_eq!(failed.as_object().unwrap().len(), 4);
        let too_small = load(serde_json::json!({
            "path": first_path, "width": 8, "height": 8, "format": "i420", "bitdepth": 8,
        }));
        assert_eq!(
            too_small,
            serde_json::json!({
                "success": false, "frame_count": 0, "frame_size": 0,
                "error": "file is smaller than one frame (48 bytes < 96 bytes/frame -- check resolution/format/bit depth)",
            })
        );
        {
            let guard = state.lock().unwrap();
            let session = guard.as_ref().unwrap();
            assert_eq!(
                (session.path.as_str(), session.width),
                (first_path.as_str(), 4)
            );
            assert_eq!(session.frame_count, 2);
        }

        let second = crate::test_support::write_i420_fixture(8, 8, &[1, 2, 3]);
        assert_eq!(
            load(serde_json::json!({
                "path": second.path().to_str().unwrap(), "width": 8, "height": 8,
                "format": "i420", "bitdepth": 8, "picture_offset": -2,
                "crop": {"left": 2, "right": 1, "top": 4, "bottom": 3},
            })),
            serde_json::json!({"success": true, "frame_count": 3, "frame_size": 96, "error": null})
        );
        let guard = state.lock().unwrap();
        let session = guard.as_ref().unwrap();
        assert_eq!(
            (session.width, session.height, session.frame_count),
            (8, 8, 3)
        );
        assert_eq!(session.picture_offset, -2);
        assert_eq!(
            (
                session.crop.left,
                session.crop.right,
                session.crop.top,
                session.crop.bottom
            ),
            (2, 1, 4, 3)
        );
    }

    /// Offsets in the range a frontend number can carry are stored as given, and each new one
    /// replaces the last.
    #[test]
    fn offsets_are_stored_as_given() {
        let file = crate::test_support::write_i420_fixture(4, 4, &[0]);
        let state = load_i420_reference(file.path(), 4, 4);
        for offset in [
            0i64,
            1,
            -1,
            i64::from(i32::MAX) + 1,
            i64::from(i32::MIN) - 1,
            (1 << 53) - 1,
            -((1 << 53) - 1),
            7,
        ] {
            let response = set_debug_yuv_offset(
                &state,
                &req(
                    430,
                    "set_debug_yuv_offset",
                    serde_json::json!({"offset": offset}),
                ),
            );
            assert!(response.ok);
            assert_eq!(response.id, 430);
            assert_eq!(response.result.unwrap(), serde_json::json!({}));
            assert_eq!(
                state.lock().unwrap().as_ref().unwrap().picture_offset,
                offset
            );
        }
    }

    /// Model of `Crop::check` written from its rules: something must be left in each direction,
    /// and the crop must start on a chroma sample of the format's grid.
    fn crop_model(format: &str, w: u32, h: u32, c: (u32, u32, u32, u32)) -> Result<(), String> {
        let (l, r, t, b) = c;
        if l + r >= w || t + b >= h {
            return Err(format!(
                "crop L{l} R{r} T{t} B{b} leaves nothing of a {w}x{h} frame"
            ));
        }
        let (hr, vr, name) = match format {
            "i420" | "nv12" | "nv21" => (2, 2, "420"),
            "i422" => (2, 1, "422"),
            _ => (1, 1, "444"),
        };
        if l % hr != 0 || t % vr != 0 {
            return Err(format!(
                "crop L{l} R{r} T{t} B{b} starts inside a {name} chroma sample: left must be a multiple of {hr} and top of {vr}"
            ));
        }
        Ok(())
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(96))]

        /// Any sequence of crops over any format and size: each is accepted exactly when the
        /// model accepts it (with the model's message otherwise), and the session always holds
        /// the last accepted crop.
        #[test]
        fn crop_requests_follow_the_model(
            format in proptest::sample::select(vec!["i420", "nv12", "nv21", "i422", "i444"]),
            w in 1u32..10,
            h in 1u32..10,
            crops in proptest::collection::vec((0u32..10, 0u32..10, 0u32..10, 0u32..10), 1..6),
        ) {
            let mut file = tempfile::NamedTempFile::new().unwrap();
            file.write_all(&vec![0u8; (w * h * 3) as usize]).unwrap();
            let state = fresh_debug_yuv_state();
            let loaded = load_debug_yuv(&state, &req(440, "load_debug_yuv", serde_json::json!({
                "path": file.path().to_str().unwrap(), "width": w, "height": h,
                "format": format, "bitdepth": 8,
            })));
            proptest::prop_assert_eq!(&loaded.result.unwrap()["success"], &serde_json::json!(true));
            let mut in_effect = (0, 0, 0, 0);
            for (l, r, t, b) in crops {
                let response = set_debug_yuv_crop(&state, &req(441, "set_debug_yuv_crop", serde_json::json!({
                    "crop": {"left": l, "right": r, "top": t, "bottom": b},
                })));
                match crop_model(format, w, h, (l, r, t, b)) {
                    Ok(()) => {
                        proptest::prop_assert!(response.ok, "{:?}", response);
                        in_effect = (l, r, t, b);
                    }
                    Err(message) => {
                        let (id, code, got) = wire_error(response);
                        proptest::prop_assert_eq!((id, code), (441, WireErrorCode::InvalidRange));
                        proptest::prop_assert_eq!(got, message);
                    }
                }
                let crop = state.lock().unwrap().as_ref().unwrap().crop;
                proptest::prop_assert_eq!((crop.left, crop.right, crop.top, crop.bottom), in_effect);
            }
        }
    }

    /// The frontend's half of the wire: the parsed field names of an `export interface`, and the
    /// string literals of an `export type` union, in `services/bridge/compareDiff.ts`.
    const COMPARE_DIFF_TS: &str =
        include_str!("../../../../frontend/services/bridge/compareDiff.ts");

    fn ts_fields(name: &str) -> std::collections::BTreeSet<String> {
        let start = COMPARE_DIFF_TS
            .find(&format!("export interface {name} "))
            .unwrap_or_else(|| panic!("{name} not in compareDiff.ts"));
        let body = &COMPARE_DIFF_TS[start..];
        let body = &body[body.find('{').unwrap() + 1..body.find("\n}").unwrap()];
        body.lines()
            .filter_map(|line| line.trim().split_once(':'))
            .map(|(field, _)| field.trim_end_matches('?').to_string())
            .collect()
    }

    fn ts_literals(name: &str) -> Vec<String> {
        let start = COMPARE_DIFF_TS
            .find(&format!("export type {name} ="))
            .unwrap_or_else(|| panic!("{name} not in compareDiff.ts"));
        let body = &COMPARE_DIFF_TS[start..];
        let body = &body[..body.find(';').unwrap()];
        body.split('"')
            .skip(1)
            .step_by(2)
            .map(str::to_string)
            .collect()
    }

    fn keys(value: &serde_json::Value) -> std::collections::BTreeSet<String> {
        value.as_object().unwrap().keys().cloned().collect()
    }

    /// Contract with `compareDiff.ts`: every result object has exactly the fields of its
    /// interface, every `DebugYuvFormat` loads, and every `DebugYuvDisplayMode` is a mode the
    /// sidecar knows (a name outside the union is refused by name).
    #[test]
    fn replies_match_the_frontends_compare_diff_types() {
        let core = Core::new();
        let (file, width, height, count) = load_reference_matching_every_frame_of(
            &core,
            &crate::test_support::fixture_first_packets(3),
        );
        let state = load_i420_reference(file.path(), width, height);
        let no = AtomicBool::new(false);

        let loaded = load_debug_yuv(
            &fresh_debug_yuv_state(),
            &req(
                450,
                "load_debug_yuv",
                serde_json::json!({
                    "path": file.path().to_str().unwrap(), "width": width, "height": height,
                    "format": "i420", "bitdepth": 8,
                }),
            ),
        );
        assert_eq!(
            keys(&loaded.result.unwrap()),
            ts_fields("LoadDebugYuvResult")
        );
        let failed = load_debug_yuv(
            &fresh_debug_yuv_state(),
            &req(
                451,
                "load_debug_yuv",
                serde_json::json!({
                    "path": "/nonexistent/x.yuv", "width": 4, "height": 4,
                    "format": "i420", "bitdepth": 8,
                }),
            ),
        );
        assert_eq!(
            keys(&failed.result.unwrap()),
            ts_fields("LoadDebugYuvResult")
        );

        let metrics = get_yuv_diff_metrics(
            &core,
            &state,
            &req(
                452,
                "get_yuv_diff_metrics",
                serde_json::json!({"frame_index": 0}),
            ),
        );
        assert_eq!(
            keys(&metrics.result.unwrap()),
            ts_fields("YuvDiffMetricsResult")
        );

        let all = metrics_all(&core, &state, &no).result.unwrap();
        assert_eq!(keys(&all), ts_fields("YuvDiffMetricsAllResult"));
        let frames = all["frames"].as_array().unwrap();
        assert_eq!(frames.len(), count);
        for f in frames {
            assert_eq!(keys(f), ts_fields("YuvDiffMetricsResult"));
        }

        let first = find_first_diff_frame(
            &core,
            &state,
            &req(453, "find_first_diff_frame", serde_json::json!({})),
            &no,
        );
        assert_eq!(
            keys(&first.result.unwrap()),
            ts_fields("FindFirstDiffFrameResult")
        );

        let formats = ts_literals("DebugYuvFormat");
        assert_eq!(formats, ["i420", "nv12", "nv21", "i422", "i444"]);
        for format in &formats {
            let probe = crate::test_support::write_i420_fixture(4, 4, &[0, 0]);
            let response = load_debug_yuv(
                &fresh_debug_yuv_state(),
                &req(
                    454,
                    "load_debug_yuv",
                    serde_json::json!({
                        "path": probe.path().to_str().unwrap(), "width": 4, "height": 4,
                        "format": format, "bitdepth": 8,
                    }),
                ),
            );
            assert_eq!(response.result.unwrap()["success"], true, "{format}");
        }

        let modes = ts_literals("DebugYuvDisplayMode");
        assert_eq!(modes, ["decoded", "reference", "diff", "amplified"]);
        for mode in &modes {
            let reply = frame(
                &core,
                &state,
                serde_json::json!({"frame_index": 0, "mode": mode}),
            );
            assert_eq!(reply.len(), 2, "{mode}");
            let ctrl: Response = serde_json::from_slice(&reply[0].1).unwrap();
            assert!(ctrl.ok, "{mode}: {ctrl:?}");
        }
        for mode in ["Diff", "DECODED", "", "amplify"] {
            let reply = frame(
                &core,
                &state,
                serde_json::json!({"frame_index": 0, "mode": mode}),
            );
            assert_eq!(
                wire_error(lone_control(reply)),
                (
                    400,
                    WireErrorCode::FrameNotFound,
                    format!("unknown debug YUV display mode: {mode}")
                )
            );
        }
    }

    /// Error injection, one cause per case, each with the code its command documents: the
    /// single-frame commands answer FRAME_NOT_FOUND, the whole-stream scans INTERNAL.
    #[test]
    fn each_failure_reaches_the_wire_with_its_commands_code() {
        let no = AtomicBool::new(false);
        let metrics = |core: &Core, state: &crate::DebugYuvSlot, index: usize| {
            get_yuv_diff_metrics(
                core,
                state,
                &req(
                    460,
                    "get_yuv_diff_metrics",
                    serde_json::json!({"frame_index": index}),
                ),
            )
        };
        let first_diff = |core: &Core, state: &crate::DebugYuvSlot| {
            find_first_diff_frame(
                core,
                state,
                &req(461, "find_first_diff_frame", serde_json::json!({})),
                &no,
            )
        };
        let all = |core: &Core, state: &crate::DebugYuvSlot| {
            get_yuv_diff_metrics_all(
                core,
                state,
                &req(462, "get_yuv_diff_metrics_all", serde_json::json!({})),
                &no,
            )
        };

        // A session but no stream A.
        let file = crate::test_support::write_i420_fixture(4, 4, &[0]);
        let state = load_i420_reference(file.path(), 4, 4);
        let bare = Core::new();
        let not_open = "stream A not open".to_string();
        assert_eq!(
            wire_error(metrics(&bare, &state, 0)),
            (460, WireErrorCode::FrameNotFound, not_open.clone())
        );
        for mode in ["decoded", "diff", "amplified"] {
            let reply = frame(
                &bare,
                &state,
                serde_json::json!({"frame_index": 0, "mode": mode}),
            );
            assert_eq!(
                wire_error(lone_control(reply)),
                (400, WireErrorCode::FrameNotFound, not_open.clone())
            );
        }
        assert_eq!(
            wire_error(first_diff(&bare, &state)),
            (461, WireErrorCode::Internal, not_open.clone())
        );
        assert_eq!(
            wire_error(all(&bare, &state)),
            (462, WireErrorCode::Internal, not_open)
        );

        // Stream A open; a reference matching it.
        let core = Core::new();
        let (file, width, height, count) = load_reference_matching_every_real_fixture_frame(&core);
        let state = load_i420_reference(file.path(), width, height);
        assert_eq!(
            wire_error(metrics(&core, &state, count)),
            (
                460,
                WireErrorCode::FrameNotFound,
                format!("frame_index {count} out of range (stream has {count} frames)")
            )
        );
        assert!(metrics(&core, &state, count - 1).ok);

        // The reference side: before its first frame, past its last.
        state.lock().unwrap().as_mut().unwrap().picture_offset = -1;
        let reply = frame(
            &core,
            &state,
            serde_json::json!({"frame_index": 0, "mode": "reference"}),
        );
        assert_eq!(
            wire_error(lone_control(reply)),
            (
                400,
                WireErrorCode::FrameNotFound,
                "frame 0 + offset -1 is negative -- no reference frame there".to_string()
            )
        );
        state.lock().unwrap().as_mut().unwrap().picture_offset = 1;
        let reply = frame(
            &core,
            &state,
            serde_json::json!({"frame_index": count - 1, "mode": "reference"}),
        );
        assert_eq!(
            wire_error(lone_control(reply)),
            (
                400,
                WireErrorCode::FrameNotFound,
                format!("reference frame {count} out of range (file has {count} frames)")
            )
        );
        state.lock().unwrap().as_mut().unwrap().picture_offset = 0;

        // A reference declared narrower than the decoded picture.
        let narrow = load_i420_reference(file.path(), width - 2, height);
        let size = format!(
            "{width}x{height} but reference frame (after crop) is {}x{height} -- \
             load a matching-resolution reference or adjust crop",
            width - 2
        );
        assert_eq!(
            wire_error(first_diff(&core, &narrow)),
            (
                461,
                WireErrorCode::Internal,
                format!("decoded frame 0 is {size}")
            )
        );
        assert_eq!(
            wire_error(all(&core, &narrow)),
            (
                462,
                WireErrorCode::Internal,
                format!("decoded frame 0 is {size}")
            )
        );

        // The reference file shrinks, then disappears, after it was loaded.
        let path = file.path().to_str().unwrap().to_string();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(0)
            .unwrap();
        let reply = frame(
            &core,
            &state,
            serde_json::json!({"frame_index": 0, "mode": "reference"}),
        );
        let (id, code, message) = wire_error(lone_control(reply));
        assert_eq!((id, code), (400, WireErrorCode::FrameNotFound));
        assert!(message.starts_with("read reference frame 0: "), "{message}");
        let (id, code, message) = wire_error(all(&core, &state));
        assert_eq!((id, code), (462, WireErrorCode::Internal));
        assert!(message.starts_with("read reference frame 0: "), "{message}");

        std::fs::remove_file(&path).unwrap();
        let (id, code, message) = wire_error(metrics(&core, &state, 0));
        assert_eq!((id, code), (460, WireErrorCode::FrameNotFound));
        assert!(
            message.starts_with(&format!("reopen {path}: ")),
            "{message}"
        );
        let (id, code, message) = wire_error(first_diff(&core, &state));
        assert_eq!((id, code), (461, WireErrorCode::Internal));
        assert!(
            message.starts_with(&format!("reopen {path}: ")),
            "{message}"
        );
    }

    /// A reference that starts at or past the end once offset (forward) has nothing to compare:
    /// no first diff after zero frames, and a whole-stream result with no frames and `null`
    /// averages -- not zeros, which the panel would plot as a real 0 dB.
    #[test]
    fn an_offset_past_the_reference_compares_nothing_and_averages_null() {
        let core = Core::new();
        let (file, width, height, count) = load_reference_matching_every_real_fixture_frame(&core);
        let state = load_i420_reference(file.path(), width, height);
        let no = AtomicBool::new(false);
        for offset in [count as i64, count as i64 + 1] {
            state.lock().unwrap().as_mut().unwrap().picture_offset = offset;
            let first = find_first_diff_frame(
                &core,
                &state,
                &req(470, "find_first_diff_frame", serde_json::json!({})),
                &no,
            );
            assert_eq!(
                first.result.unwrap(),
                serde_json::json!({"frame_index": null, "total_checked": 0})
            );
            assert_eq!(
                metrics_all(&core, &state, &no).result.unwrap(),
                serde_json::json!({
                    "frame_count": 0, "average_psnr": null, "average_ssim": null, "frames": [],
                })
            );
        }
        // One frame short of the end: exactly the last decoded frame against the last reference
        // frame is compared, and since the stream's frames differ from each other that one is a
        // mismatch.
        state.lock().unwrap().as_mut().unwrap().picture_offset = count as i64 - 1;
        let all = metrics_all(&core, &state, &no).result.unwrap();
        assert_eq!(all["frame_count"], 1);
        assert_eq!(all["frames"][0]["frame_index"], 0);
        assert_eq!(all["average_psnr"], all["frames"][0]["psnr_avg"]);
        assert_eq!(all["average_ssim"], all["frames"][0]["ssim_y"]);

        // Offset 0 with an identical reference: nothing differs and every frame was checked.
        state.lock().unwrap().as_mut().unwrap().picture_offset = 0;
        let first = find_first_diff_frame(
            &core,
            &state,
            &req(471, "find_first_diff_frame", serde_json::json!({})),
            &no,
        );
        assert_eq!(
            first.result.unwrap(),
            serde_json::json!({"frame_index": null, "total_checked": count})
        );
    }

    /// Differential: every frame of the whole-stream reply is, field for field, the single-frame
    /// reply for that index, and the averages are the arithmetic means of the frames'
    /// `psnr_avg` and `ssim_y`. The reference is damaged differently per frame and per plane so
    /// that no two fields can be swapped unnoticed.
    #[test]
    fn whole_stream_metrics_are_the_single_frame_metrics_and_their_mean() {
        let core = Core::new();
        // The whole fixture (#832, back from the six packets #827 had to cut it to): the
        // single-frame replies continue one decoder, so asking for every frame in order decodes
        // each packet once.
        let (file, width, height, count) = load_reference_matching_every_real_fixture_frame(&core);
        assert_eq!(count, 250);
        let (w, h) = (width as usize, height as usize);
        let frame_bytes = w * h * 3 / 2;
        let chroma = (w / 2) * (h / 2);
        let mut bytes = std::fs::read(file.path()).unwrap();
        // frame 0: luma only; frame 1: U only; frame 2: U and V by different amounts; the rest
        // untouched.
        for b in &mut bytes[..w * 4] {
            *b ^= 0x10;
        }
        let u1 = frame_bytes + w * h;
        for b in &mut bytes[u1..u1 + chroma / 2] {
            *b ^= 0x08;
        }
        let u2 = 2 * frame_bytes + w * h;
        for b in &mut bytes[u2..u2 + chroma] {
            *b ^= 0x04;
        }
        for b in &mut bytes[u2 + chroma..u2 + 2 * chroma] {
            *b ^= 0x20;
        }
        std::fs::write(file.path(), &bytes).unwrap();
        let state = load_i420_reference(file.path(), width, height);

        let all = metrics_all(&core, &state, &AtomicBool::new(false))
            .result
            .unwrap();
        let frames = all["frames"].as_array().unwrap();
        assert_eq!(all["frame_count"], count);
        assert_eq!(frames.len(), count);
        let before = crate::decode_feed::packets_sent_on_this_thread();
        let started = std::time::Instant::now();
        for (i, f) in frames.iter().enumerate() {
            let single = get_yuv_diff_metrics(
                &core,
                &state,
                &req(
                    480,
                    "get_yuv_diff_metrics",
                    serde_json::json!({"frame_index": i}),
                ),
            );
            assert_eq!(&single.result.unwrap(), f, "frame {i}");
        }
        // One decode per packet (from the stream start per frame it was n(n+1)/2 = 31 375), and
        // far below the minutes the quadratic path took.
        assert_eq!(
            crate::decode_feed::packets_sent_on_this_thread() - before,
            count
        );
        assert!(
            started.elapsed() < std::time::Duration::from_secs(60),
            "{:?}",
            started.elapsed()
        );
        let f = |i: usize, key: &str| frames[i][key].clone();
        assert_eq!(f(0, "has_mismatch"), true);
        assert_eq!(f(0, "max_diff_y"), 0x10);
        assert!(f(0, "ssim_y").as_f64().unwrap() < 1.0);
        assert_eq!(
            (f(0, "psnr_u"), f(0, "psnr_v")),
            (100.0.into(), 100.0.into())
        );
        for i in [1, 2] {
            assert_eq!(
                f(i, "has_mismatch"),
                false,
                "chroma alone is not a luma mismatch"
            );
            assert_eq!((f(i, "psnr_y"), f(i, "ssim_y")), (100.0.into(), 1.0.into()));
        }
        assert_eq!(f(1, "psnr_v"), 100.0);
        assert!(f(1, "psnr_u").as_f64().unwrap() < 100.0);
        let (u, v) = (
            f(2, "psnr_u").as_f64().unwrap(),
            f(2, "psnr_v").as_f64().unwrap(),
        );
        assert!(v < u && u < 100.0, "V was damaged more than U: u {u} v {v}");
        for i in 3..count {
            assert_eq!(f(i, "psnr_avg"), 100.0);
        }
        let mean =
            |key: &str| frames.iter().map(|f| f[key].as_f64().unwrap()).sum::<f64>() / count as f64;
        assert_eq!(all["average_psnr"].as_f64().unwrap(), mean("psnr_avg"));
        assert_eq!(all["average_ssim"].as_f64().unwrap(), mean("ssim_y"));
        assert!(mean("psnr_avg") < 100.0 && mean("ssim_y") < 1.0);
    }

    /// The `amplify` param reaches the amplified view: a reference sample raised by 10 shows as
    /// `128 - 10 * amplify` (clamped), with an absent or zero factor counted as 1, while the
    /// plain diff shows 10 whatever the factor. Every other sample is neutral and chroma is flat
    /// mid-gray.
    #[test]
    fn the_amplify_param_scales_only_the_amplified_view() {
        let core = Core::new();
        let (file, width, height) = load_reference_matching_real_fixture_frame_zero(&core);
        let mut bytes = std::fs::read(file.path()).unwrap();
        let y_len = (width * height) as usize;
        let at = bytes[..y_len].iter().position(|&b| b <= 200).unwrap();
        bytes[at] += 10;
        std::fs::write(file.path(), &bytes).unwrap();
        let state = load_i420_reference(file.path(), width, height);

        let view = |mode: &str, amplify: Option<u32>| {
            let mut params = serde_json::json!({"frame_index": 0, "mode": mode});
            if let Some(a) = amplify {
                params["amplify"] = a.into();
            }
            let reply = frame(&core, &state, params);
            assert_eq!(reply.len(), 2, "{mode} {amplify:?}");
            let ctrl: Response = serde_json::from_slice(&reply[0].1).unwrap();
            assert_eq!(ctrl.id, 400);
            assert_eq!(ctrl.result.unwrap()["y_len"], y_len);
            reply[1].1.clone()
        };
        let expect = |neutral: u8, marked: u8| {
            let mut y = vec![neutral; y_len];
            y[at] = marked;
            let chroma = bytes.len() - y_len;
            [y, vec![128u8; chroma]].concat()
        };
        for amplify in [None, Some(0), Some(1)] {
            assert_eq!(view("amplified", amplify), expect(128, 118), "{amplify:?}");
        }
        assert_eq!(view("amplified", Some(3)), expect(128, 98));
        assert_eq!(view("amplified", Some(12)), expect(128, 8));
        assert_eq!(view("amplified", Some(13)), expect(128, 0));
        assert_eq!(view("amplified", Some(255)), expect(128, 0));
        for amplify in [None, Some(1), Some(13)] {
            assert_eq!(view("diff", amplify), expect(0, 10), "{amplify:?}");
        }
    }

    /// The largest `frame_index` the wire accepts, set against an offset that reaches it, is
    /// FRAME_NOT_FOUND with the true reference index -- the old i64 arithmetic wrapped it to
    /// reference frame 0 (offset 1) or called it negative (offset 0) (#761).
    #[test]
    fn the_largest_wire_frame_index_is_out_of_range_under_any_offset() {
        let file = crate::test_support::write_i420_fixture(4, 4, &[5]);
        let state = load_i420_reference(file.path(), 4, 4);
        let core = Core::new();
        for (offset, want) in [
            (
                0i64,
                "reference frame 18446744073709551615 out of range (file has 1 frames)",
            ),
            (
                1,
                "reference frame 18446744073709551616 out of range (file has 1 frames)",
            ),
            (
                i64::MAX,
                "reference frame 27670116110564327422 out of range (file has 1 frames)",
            ),
        ] {
            let response = set_debug_yuv_offset(
                &state,
                &req(
                    431,
                    "set_debug_yuv_offset",
                    serde_json::json!({"offset": offset}),
                ),
            );
            assert!(response.ok);
            let reply = frame(
                &core,
                &state,
                serde_json::json!({"frame_index": u64::MAX, "mode": "reference"}),
            );
            assert_eq!(
                wire_error(lone_control(reply)),
                (400, WireErrorCode::FrameNotFound, want.to_string()),
                "offset {offset}"
            );
        }
    }
}
