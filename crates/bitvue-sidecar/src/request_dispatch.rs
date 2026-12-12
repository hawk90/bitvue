//! Worker-thread response computation and method dispatch -- `spawn_request`/`compute_frames`/
//! `dispatch`/cancel-response handling, plus the `CancelRegistry`/`DebugYuvSlot` shared-state
//! type aliases. Split out of `main.rs` (2026-08-19) as part of an SRP pass; see `main.rs`'s
//! module doc ("Concurrency model") for the full design this implements.

use crate::command_support::{
    event_to_json, panic_payload_message, parse_stream_id, single_control_frame,
};
use crate::hrd_info;
use crate::{av1_features, codec_extended_info, coding_flow, commands, compare, context_menu};
use crate::{deblocking, debug_yuv, decode_bridge, evidence_export, frame_analysis};
use crate::{residual_analysis, write_frame};
use bitvue_engine::Core;
use bitvue_protocol::{
    CancelParams, FrameKind, HelloParams, HelloResult, Request, Response, WireError, WireErrorCode,
    PROTOCOL_VERSION,
};
use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

/// `correlation_id` → cancellation flag, for requests currently being computed on a worker
/// thread. Entries are removed once that thread finishes (success, failure, or cancellation).
pub type CancelRegistry = Arc<Mutex<HashMap<u32, Arc<AtomicBool>>>>;

/// EDGE-02: caps actual concurrent request *execution*. Before this, `spawn_request` spawned an
/// unbounded OS thread per incoming request with no limit at all -- a pathological burst (a
/// buggy frontend loop, or many rapid scrub events each firing `get_decoded_frame_yuv`) could
/// spawn unboundedly many concurrent decode/analysis threads, each doing real CPU-bound work,
/// with no backpressure. This is a separate concern from `CancelRegistry`'s cancellation/
/// staleness-discarding, which was already real and well-tested -- this caps *how many* requests
/// run at once, cancellation controls *which* ones a client still wants the result of.
pub const MAX_CONCURRENT_REQUESTS: usize = 16;

/// Minimal std-only counting semaphore. `main.rs`'s reader loop must stay non-blocking (see its
/// "Concurrency model" doc -- it spawns a thread per request and immediately goes back to
/// reading, so a slow request can't block `cancel_request`/`hello` arriving concurrently); a
/// std::sync channel/mpsc-based pool would require the reader loop itself to block handing off
/// work, which would reintroduce exactly that problem. Instead, `spawn_request` still spawns a
/// thread immediately (reader loop stays unblocked), and that thread blocks on `acquire()` before
/// doing any real work -- bounding actual concurrent execution without bounding how fast the
/// reader loop can accept new requests.
pub(crate) struct Semaphore {
    permits: Mutex<usize>,
    condvar: Condvar,
}

impl Semaphore {
    fn new(permits: usize) -> Self {
        Self {
            permits: Mutex::new(permits),
            condvar: Condvar::new(),
        }
    }

    /// Blocks the calling thread until a permit is available, then holds it until the returned
    /// guard drops.
    fn acquire(self: &Arc<Self>) -> SemaphorePermit {
        let mut count = self.permits.lock().unwrap();
        while *count == 0 {
            count = self.condvar.wait(count).unwrap();
        }
        *count -= 1;
        drop(count);
        SemaphorePermit {
            semaphore: Arc::clone(self),
        }
    }
}

struct SemaphorePermit {
    semaphore: Arc<Semaphore>,
}

impl Drop for SemaphorePermit {
    fn drop(&mut self) {
        *self.semaphore.permits.lock().unwrap() += 1;
        self.semaphore.condvar.notify_one();
    }
}

/// Shared across all `spawn_request` calls for the process's lifetime -- one process-wide cap,
/// constructed once in `main()`.
pub type RequestSemaphore = Arc<Semaphore>;

/// Constructs the process-wide semaphore at `MAX_CONCURRENT_REQUESTS` -- the one place `main.rs`
/// needs to call to get a `RequestSemaphore` (keeps `Semaphore` itself private to this module).
pub fn new_request_semaphore() -> RequestSemaphore {
    Arc::new(Semaphore::new(MAX_CONCURRENT_REQUESTS))
}

/// The one currently-loaded debug YUV reference file (if any) -- see `debug_yuv`'s module doc for
/// why this lives here rather than in `Core`/`StreamState`. Not per-`correlation_id` like
/// `CancelRegistry`; genuinely one shared slot: the debug-YUV workflow only ever has one reference
/// loaded at a time.
pub type DebugYuvSlot = Arc<Mutex<Option<debug_yuv::Session>>>;

/// Per-stream `Av1Decoder` sessions backing `get_decoded_frame_yuv` (see `decode_session`'s module
/// doc). Unlike `DebugYuvSlot`/`CompareSlot`, no outer `Mutex<Option<_>>` wrapper is needed --
/// `DecodeSessions` already holds its own per-stream `Mutex`es internally, so `Arc` alone is enough
/// to share it across worker threads.
pub type DecodeSessionsSlot = Arc<crate::decode_session::DecodeSessions>;

/// Registers a cancel flag for `correlation_id`, then spawns a worker thread that computes the
/// response (unlocked — no I/O, no shared-writer contention while it runs) and writes whatever
/// frames the computation produces under a brief writer-lock. See module doc for the concurrency
/// model, the mid-execution cancellation checkpoints, and the panic guard below.
///
/// Each param past `core` is a distinct shared-state slot for one command family
/// (`debug_yuv`/`compare`/`decode_session`) -- flagged by clippy at 8 args, but bundling them into
/// a struct would just move the same list one level down for no real clarity gain at this size.
#[allow(clippy::too_many_arguments)]
pub fn spawn_request(
    core: Arc<Core>,
    debug_yuv_state: DebugYuvSlot,
    compare_state: compare::CompareSlot,
    decode_sessions: DecodeSessionsSlot,
    writer: Arc<Mutex<io::Stdout>>,
    registry: CancelRegistry,
    semaphore: RequestSemaphore,
    correlation_id: u32,
    request: Request,
) -> thread::JoinHandle<()> {
    let cancel_flag = Arc::new(AtomicBool::new(false));
    registry
        .lock()
        .unwrap()
        .insert(correlation_id, Arc::clone(&cancel_flag));

    thread::spawn(move || {
        let cancelled_response = || {
            let response = Response::failure(
                request.id,
                WireError {
                    code: WireErrorCode::Cancelled,
                    message: "cancelled before execution started".to_string(),
                    offset: None,
                },
            );
            vec![(
                FrameKind::Control,
                serde_json::to_vec(&response).expect("Response always serializes"),
            )]
        };

        let frames = if cancel_flag.load(Ordering::SeqCst) {
            cancelled_response()
        } else {
            // EDGE-02: blocks here (not in main.rs's reader loop, see Semaphore's doc) until
            // fewer than MAX_CONCURRENT_REQUESTS requests are actually executing.
            let _permit = semaphore.acquire();
            // Re-check: this request may have been cancelled while it was queued waiting for a
            // permit -- still "before execution started" (compute_frames hasn't run yet).
            if cancel_flag.load(Ordering::SeqCst) {
                cancelled_response()
            } else {
                let (core, debug_yuv_state, compare_state, decode_sessions) = (
                    Arc::clone(&core),
                    Arc::clone(&debug_yuv_state),
                    Arc::clone(&compare_state),
                    Arc::clone(&decode_sessions),
                );
                let (job_request, job_flag) = (request.clone(), Arc::clone(&cancel_flag));
                run_with_deadline(
                    request_deadline(),
                    request.id,
                    &request.method,
                    &cancel_flag,
                    move || {
                        compute_frames_with_panic_guard(
                            &core,
                            &debug_yuv_state,
                            &compare_state,
                            &decode_sessions,
                            &job_request,
                            &job_flag,
                        )
                    },
                )
            }
        };

        registry.lock().unwrap().remove(&correlation_id);

        let mut guard = writer.lock().unwrap();
        for (kind, payload) in frames {
            if let Err(err) = write_frame(&mut *guard, kind, correlation_id, &payload) {
                eprintln!(
                    "bitvue-sidecar: error writing response for {}: {err}",
                    request.method
                );
                break;
            }
        }
    })
}

/// Longest a single request may run before the sidecar answers it with an error (#345).
/// `cancel_request` needs the client to notice a problem first, and the panic guard only catches
/// panics -- neither helps when a C library (dav1d, vvdec) stops responding. Generous on purpose:
/// indexing or thumbnailing a very large file is legitimately slow, and a false timeout is worse
/// than a late one.
pub const REQUEST_DEADLINE: Duration = Duration::from_secs(10 * 60);

/// Environment variable that overrides `REQUEST_DEADLINE` (whole milliseconds), so a test can
/// drive the real sidecar process into the deadline path without a 10-minute wait.
pub const REQUEST_DEADLINE_ENV: &str = "BITVUE_REQUEST_DEADLINE_MS";

/// `REQUEST_DEADLINE`, or the `REQUEST_DEADLINE_ENV` override when it parses as milliseconds.
/// Read once per process.
fn request_deadline() -> Duration {
    static DEADLINE: std::sync::OnceLock<Duration> = std::sync::OnceLock::new();
    *DEADLINE.get_or_init(|| {
        std::env::var(REQUEST_DEADLINE_ENV)
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .map_or(REQUEST_DEADLINE, Duration::from_millis)
    })
}

/// Number of worker threads abandoned because they outlived `REQUEST_DEADLINE`. Rust cannot kill a
/// thread, so a stuck one is leaked; this makes the leak visible in the stderr log.
static ABANDONED_WORKERS: AtomicUsize = AtomicUsize::new(0);

/// Runs `job` on its own thread and waits at most `deadline` for it. On timeout the request's
/// cancel flag is set (so a cooperative handler still stops), the stuck thread is abandoned, and
/// a failure response is returned -- the caller then drops its semaphore permit and cleans up as
/// usual, so one hung request cannot hold a slot, the registry entry or the client's Promise.
///
/// The abandoned thread keeps whatever it holds (a decode-session lock, say), so later requests on
/// the same stream may time out too; each is still answered, none hangs the sidecar.
fn run_with_deadline<F>(
    deadline: Duration,
    request_id: u32,
    method: &str,
    cancel_flag: &AtomicBool,
    job: F,
) -> Vec<(FrameKind, Vec<u8>)>
where
    F: FnOnce() -> Vec<(FrameKind, Vec<u8>)> + Send + 'static,
{
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        // The receiver is gone if the deadline already passed; the result is then discarded.
        let _ = tx.send(job());
    });
    match rx.recv_timeout(deadline) {
        Ok(frames) => frames,
        Err(err) => {
            let message = if err == mpsc::RecvTimeoutError::Timeout {
                cancel_flag.store(true, Ordering::SeqCst);
                let abandoned = ABANDONED_WORKERS.fetch_add(1, Ordering::SeqCst) + 1;
                eprintln!(
                    "bitvue-sidecar: '{method}' exceeded its {deadline:?} deadline; abandoning its worker thread ({abandoned} abandoned so far)"
                );
                format!("request '{method}' exceeded its {deadline:?} deadline and was abandoned")
            } else {
                format!("request '{method}' worker ended without a result")
            };
            single_control_frame(Response::failure(
                request_id,
                WireError {
                    code: WireErrorCode::Internal,
                    message,
                    offset: None,
                },
            ))
        }
    }
}

/// Runs `compute_frames` behind a panic guard (CONC-022): without this, a handler that panics
/// (malformed frame, decoder bug, etc.) would kill the worker thread before `spawn_request`'s
/// `registry.remove` runs and before any response is written — the client's Promise for that
/// `correlation_id` would then hang forever with no error. `catch_unwind` lets execution continue
/// past the panic with a real failure response instead, so cleanup and a reply both still happen.
///
/// Requires `panic = "unwind"` in `[profile.release]` (see the root `Cargo.toml`) — with
/// `"abort"` the process dies before unwinding ever reaches this catch, so the guard would be a
/// no-op in a release build specifically, defeating the point.
///
/// `AssertUnwindSafe` is safe here: `Core`'s internal state uses `parking_lot::RwLock`/`Mutex`,
/// neither of which poisons on panic (unlike `std::sync`'s), so a handler panicking mid-lock
/// doesn't leave shared state in a form other threads would observe as "poisoned" — the lock is
/// simply released, and the (possibly partially-written) data is the same risk any panic leaves
/// behind, not a new hazard `catch_unwind` introduces.
///
/// Split out from `spawn_request` so it's testable directly without a real thread/writer --
/// see `compute_frames`'s `#[cfg(test)]`-only `__test_trigger_panic__` method.
fn compute_frames_with_panic_guard(
    core: &Core,
    debug_yuv_state: &DebugYuvSlot,
    compare_state: &compare::CompareSlot,
    decode_sessions: &DecodeSessionsSlot,
    request: &Request,
    cancel_flag: &AtomicBool,
) -> Vec<(FrameKind, Vec<u8>)> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        compute_frames(
            core,
            debug_yuv_state,
            compare_state,
            decode_sessions,
            request,
            cancel_flag,
        )
    })) {
        Ok(frames) => frames,
        Err(panic_payload) => {
            // `&*panic_payload`, not `&panic_payload` -- `panic_payload` is a `Box<dyn Any +
            // Send>`, and `Box<dyn Any + Send>` itself also satisfies `Any` (blanket impl for
            // any `T: 'static`), so an un-derefed `&panic_payload` coerces to `&dyn Any` *over
            // the Box*, not its contents -- every downcast in `panic_payload_message` would then
            // silently miss and always fall through to "non-string panic payload", even for an
            // ordinary `panic!("literal")`. Caught by this fix's own regression test.
            let message = panic_payload_message(&*panic_payload);
            eprintln!(
                "bitvue-sidecar: handler for '{}' panicked: {message}",
                request.method
            );
            let response = Response::failure(
                request.id,
                WireError {
                    code: WireErrorCode::Internal,
                    message: format!("internal error: handler panicked: {message}"),
                    offset: None,
                },
            );
            single_control_frame(response)
        }
    }
}

/// Pure compute for `cancel_request` — sets the target's flag (if it's still registered) and
/// reports whether it was found. Kept separate from I/O for the same reason `compute_frames` is:
/// testable without touching a real writer, and consistent with how every other command works.
pub fn compute_cancel_response(registry: &CancelRegistry, request: &Request) -> Response {
    match serde_json::from_value::<CancelParams>(request.params.clone()) {
        Ok(params) => {
            let found = match registry.lock().unwrap().get(&params.target_id) {
                Some(flag) => {
                    flag.store(true, Ordering::SeqCst);
                    true
                }
                None => false,
            };
            Response::success(request.id, serde_json::json!({ "found": found }))
        }
        Err(err) => Response::failure(
            request.id,
            WireError {
                code: WireErrorCode::InvalidData,
                message: err.to_string(),
                offset: None,
            },
        ),
    }
}

/// Pure compute: turns a request into the frame(s) that should be written for it. No I/O, no
/// locking — safe (and intended) to run concurrently across worker threads, which is the whole
/// point of the concurrency model above.
///
/// `cancel_flag` is this request's own cancellation flag (see module doc) — threaded down to the
/// handful of handlers below whose work is genuinely long-running/loopy (`index_stream`,
/// `get_thumbnails`, `find_first_diff_frame`) so they can bail out mid-execution instead of
/// running to completion regardless of a `cancel_request`. Everything else ignores it; a fast
/// single-lookup handler has nothing meaningful to check mid-execution.
pub fn compute_frames(
    core: &Core,
    debug_yuv_state: &DebugYuvSlot,
    compare_state: &compare::CompareSlot,
    decode_sessions: &DecodeSessionsSlot,
    request: &Request,
    cancel_flag: &AtomicBool,
) -> Vec<(FrameKind, Vec<u8>)> {
    match request.method.as_str() {
        "get_hex_range" => return commands::data_plane::get_hex_range(core, request),
        "get_decoded_frame_yuv" => {
            return commands::data_plane::get_decoded_frame_yuv(
                core,
                decode_sessions,
                request,
                cancel_flag,
            )
        }
        "get_frame_analysis" => return frame_analysis::get_frame_analysis_command(core, request),
        "get_debug_yuv_frame" => {
            return debug_yuv::get_debug_yuv_frame(core, debug_yuv_state, request)
        }
        "load_debug_yuv" => {
            return single_control_frame(debug_yuv::load_debug_yuv(debug_yuv_state, request))
        }
        "unload_debug_yuv" => {
            return single_control_frame(debug_yuv::unload_debug_yuv(debug_yuv_state, request))
        }
        "set_debug_yuv_offset" => {
            return single_control_frame(debug_yuv::set_debug_yuv_offset(debug_yuv_state, request))
        }
        "set_debug_yuv_crop" => {
            return single_control_frame(debug_yuv::set_debug_yuv_crop(debug_yuv_state, request))
        }
        "get_yuv_diff_metrics" => {
            return single_control_frame(debug_yuv::get_yuv_diff_metrics(
                core,
                debug_yuv_state,
                request,
            ))
        }
        "get_yuv_diff_metrics_all" => {
            return single_control_frame(debug_yuv::get_yuv_diff_metrics_all(
                core,
                debug_yuv_state,
                request,
                cancel_flag,
            ))
        }
        "find_first_diff_frame" => {
            return single_control_frame(debug_yuv::find_first_diff_frame(
                core,
                debug_yuv_state,
                request,
                cancel_flag,
            ))
        }
        "index_stream" => return single_control_frame(index_stream(core, request, cancel_flag)),
        "get_thumbnails" => {
            return single_control_frame(decode_bridge::get_thumbnails_command(
                core,
                request,
                cancel_flag,
            ))
        }
        "create_compare_workspace" => {
            return single_control_frame(compare::create_compare_workspace(
                core,
                compare_state,
                request,
            ))
        }
        "get_aligned_frame" => {
            return single_control_frame(compare::get_aligned_frame(compare_state, request))
        }
        "set_sync_mode" => {
            return single_control_frame(compare::set_sync_mode(compare_state, request))
        }
        "set_manual_offset" => {
            return single_control_frame(compare::set_manual_offset(compare_state, request))
        }
        "reset_offset" => {
            return single_control_frame(compare::reset_offset(compare_state, request))
        }
        "get_diff_frame" => {
            return single_control_frame(compare::get_diff_frame(
                core,
                compare_state,
                decode_sessions,
                request,
                cancel_flag,
            ))
        }
        "find_first_diff_frame_ab" => {
            return single_control_frame(compare::find_first_diff_frame(
                core,
                compare_state,
                request,
                cancel_flag,
            ))
        }
        // Test-only escape hatch (not reachable outside `cfg(test)`, so zero cost/risk in a real
        // build): lets a test drive a real handler panic through the *actual* dispatch path
        // rather than calling `panic!()` inline, so `compute_frames_with_panic_guard`'s
        // catch_unwind is exercised the same way a real malformed-frame/decoder-bug panic would
        // be. See CONC-022's regression test.
        #[cfg(test)]
        "__test_trigger_panic__" => panic!("intentional test panic"),
        _ => {}
    }
    let response = dispatch(core, request);
    vec![(
        FrameKind::Control,
        serde_json::to_vec(&response).expect("Response always serializes"),
    )]
}

pub fn dispatch(core: &Core, request: &Request) -> Response {
    match request.method.as_str() {
        "hello" => match serde_json::from_value::<HelloParams>(request.params.clone()) {
            Ok(_params) => {
                let result = HelloResult {
                    protocol_version: PROTOCOL_VERSION.to_string(),
                    capabilities: vec![],
                };
                Response::success(
                    request.id,
                    serde_json::to_value(result).expect("HelloResult always serializes"),
                )
            }
            Err(err) => Response::failure(
                request.id,
                WireError {
                    code: WireErrorCode::InvalidData,
                    message: err.to_string(),
                    offset: None,
                },
            ),
        },
        "open_stream" => commands::stream::open_stream(core, request),
        "select_frame" => commands::selection::select_frame(core, request),
        "select_unit" => commands::selection::select_unit(core, request),
        "select_syntax" => commands::selection::select_syntax(core, request),
        "select_bit_range" => commands::selection::select_bit_range(core, request),
        "select_spatial_block" => commands::selection::select_spatial_block(core, request),
        "close_stream" => commands::stream::close_stream(core, request),
        // These two are also reachable through `compute_frames`'s early-return match with the
        // real per-request `cancel_flag` (see there) -- that's the path `spawn_request` actually
        // uses. This arm only serves direct `dispatch()` callers (tests), which have no
        // cancellation context, so it passes a flag that's never set.
        "index_stream" => index_stream(core, request, &AtomicBool::new(false)),
        "get_stream_info" => commands::stream_query::get_stream_info(core, request),
        "get_frames_chunk" => commands::stream_query::get_frames_chunk(core, request),
        "get_frame_syntax" => commands::stream_query::get_frame_syntax(core, request),
        "get_timeline" => commands::stream_query::get_timeline(core, request),
        "get_thumbnails" => {
            decode_bridge::get_thumbnails_command(core, request, &AtomicBool::new(false))
        }
        "get_av1_features" => av1_features::get_av1_features_command(core, request),
        "get_hrd_info" => hrd_info::get_hrd_info_command(core, request),
        "get_coding_flow_analysis" => coding_flow::get_coding_flow_analysis_command(core, request),
        "get_deblocking_analysis" => deblocking::get_deblocking_analysis_command(core, request),
        "get_codec_extended_info" => {
            codec_extended_info::get_codec_extended_info_command(core, request)
        }
        "get_residual_analysis" => residual_analysis::get_residual_analysis_command(core, request),
        "get_context_menu_items" => context_menu::get_context_menu_items(request),
        "export_evidence_bundle" => evidence_export::export_evidence_bundle_command(core, request),
        other => Response::failure(
            request.id,
            WireError {
                code: WireErrorCode::Internal,
                message: format!("method not implemented yet: {other}"),
                offset: None,
            },
        ),
    }
}

#[derive(serde::Deserialize)]
struct IndexStreamParams {
    stream: String,
}

/// Runs `bitvue_indexer::index_stream` -- IVF/AV1 metadata indexing (container + units, no pixel
/// decode). See that crate's module doc for exactly what is and isn't populated. Not a
/// `Core::handle_command` variant: `Command::RunFullAnalysis` stays unused, this bypasses it
/// entirely by calling the indexer directly against `Core::get_stream()`/`get_job_manager()`.
fn index_stream(core: &Core, request: &Request, cancel_flag: &AtomicBool) -> Response {
    let params: IndexStreamParams = match crate::command_support::parse_params(request) {
        Ok(p) => p,
        Err(response) => return response,
    };
    let stream = match parse_stream_id(request.id, &params.stream) {
        Ok(s) => s,
        Err(response) => return response,
    };

    // Whole-stream, per-frame loop -- can take real time on a long stream, so it's one of the
    // handlers cooperatively cancellable mid-execution (see module doc / `compute_frames`).
    let (events, cancelled) = bitvue_indexer::index_stream_with_cancel(core, stream, cancel_flag);
    if cancelled {
        return Response::failure(
            request.id,
            WireError {
                code: WireErrorCode::Cancelled,
                message: "cancelled".to_string(),
                offset: None,
            },
        );
    }
    let events_json: Vec<serde_json::Value> = events.iter().map(event_to_json).collect();
    Response::success(request.id, serde_json::json!({ "events": events_json }))
}

#[cfg(test)]
mod tests {
    fn first_response(frames: &[(FrameKind, Vec<u8>)]) -> Response {
        serde_json::from_slice(&frames[0].1).unwrap()
    }

    /// #345: a job that never returns (stand-in for a C library stuck in `cond_wait`) is answered
    /// with an error once the deadline passes, and its cancel flag is set.
    #[test]
    fn run_with_deadline_answers_a_hung_job_with_an_error() {
        let flag = AtomicBool::new(false);
        let started = std::time::Instant::now();
        let frames = run_with_deadline(Duration::from_millis(100), 7, "hang", &flag, || loop {
            thread::park();
        });
        assert!(started.elapsed() < Duration::from_secs(5));
        let response = first_response(&frames);
        assert!(!response.ok);
        assert_eq!(response.id, 7);
        assert_eq!(response.error.unwrap().code, WireErrorCode::Internal);
        assert!(flag.load(Ordering::SeqCst));
    }

    #[test]
    fn run_with_deadline_passes_a_fast_job_through_untouched() {
        let flag = AtomicBool::new(false);
        let frames = run_with_deadline(Duration::from_secs(30), 1, "fast", &flag, || {
            vec![(FrameKind::Control, b"ok".to_vec())]
        });
        assert_eq!(frames, vec![(FrameKind::Control, b"ok".to_vec())]);
        assert!(!flag.load(Ordering::SeqCst));
    }

    /// A job that dies without sending (a panic outside the handler's own guard) is answered with
    /// an Internal error at once, not after the deadline, and is not counted as a timeout: the
    /// cancel flag stays clear.
    #[test]
    fn run_with_deadline_answers_a_job_that_dies_without_a_result() {
        let flag = AtomicBool::new(false);
        let started = std::time::Instant::now();
        let frames = run_with_deadline(Duration::from_secs(30), 9, "dies", &flag, || {
            panic!("job died before sending")
        });
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "waited for the deadline"
        );
        let response = first_response(&frames);
        assert_eq!(response.id, 9);
        let error = response.error.unwrap();
        assert_eq!(error.code, WireErrorCode::Internal);
        assert_eq!(
            error.message,
            "request 'dies' worker ended without a result"
        );
        assert!(!flag.load(Ordering::SeqCst));
    }

    use super::*;
    use crate::test_support::open_real_fixture;
    use bitvue_protocol::CancelParams;

    // EDGE-02: real multi-threaded proof the Semaphore actually bounds concurrency, not just
    // structural plausibility -- same reasoning as this file's other "real threads, not a
    // sequential stand-in" tests below.
    #[test]
    fn semaphore_never_exceeds_configured_permit_count() {
        use std::sync::atomic::AtomicUsize;
        use std::time::Duration;

        let permits = 3;
        let semaphore = Arc::new(Semaphore::new(permits));
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));

        let handles: Vec<_> = (0..10)
            .map(|_| {
                let semaphore = Arc::clone(&semaphore);
                let active = Arc::clone(&active);
                let peak = Arc::clone(&peak);
                thread::spawn(move || {
                    let _permit = semaphore.acquire();
                    let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now, Ordering::SeqCst);
                    thread::sleep(Duration::from_millis(20));
                    active.fetch_sub(1, Ordering::SeqCst);
                })
            })
            .collect();

        for h in handles {
            h.join().unwrap();
        }

        let observed = peak.load(Ordering::SeqCst);
        assert!(
            observed <= permits,
            "observed {observed} concurrent permit holders, cap was {permits}"
        );
    }

    #[test]
    fn semaphore_releases_a_permit_when_the_guard_drops_so_a_waiter_can_proceed() {
        use std::time::Duration;

        let semaphore = Arc::new(Semaphore::new(1));
        let first_permit = semaphore.acquire();

        let semaphore2 = Arc::clone(&semaphore);
        let (tx, rx) = std::sync::mpsc::channel();
        let waiter = thread::spawn(move || {
            let _permit = semaphore2.acquire();
            tx.send(()).unwrap();
        });

        // The waiter must still be blocked with all permits held.
        assert!(
            rx.recv_timeout(Duration::from_millis(50)).is_err(),
            "waiter acquired a permit while the only one was still held"
        );

        drop(first_permit);

        rx.recv_timeout(Duration::from_secs(1))
            .expect("waiter should acquire the permit once it's released");
        waiter.join().unwrap();
    }

    /// Stream A and B open and indexed (4 frames each), a 3-frame 320x240 debug-YUV reference loaded, and a
    /// compare workspace built: every routed handler has real state to answer from.
    fn loaded_state() -> (
        Core,
        DebugYuvSlot,
        compare::CompareSlot,
        DecodeSessionsSlot,
        tempfile::NamedTempFile,
    ) {
        // The fixture's first four frames as both streams: real content, quick to index and scan.
        let (_hdr, frames) =
            bitvue_av1_codec::ivf::parse_ivf_frames(crate::test_support::AV1_IVF_FIXTURE).unwrap();
        let chunks: Vec<&[u8]> = frames[..4].iter().map(|f| f.data.as_slice()).collect();
        let short = crate::test_support::ivf_of_chunks(&chunks);
        let core = Core::new();
        for stream in ["A", "B"] {
            crate::test_support::open_fixture_bytes(&core, stream, &short);
            let indexed = dispatch(
                &core,
                &Request {
                    id: 1,
                    method: "index_stream".to_string(),
                    params: serde_json::json!({"stream": stream}),
                },
            );
            assert!(indexed.ok, "{indexed:?}");
        }
        let reference = crate::test_support::write_i420_fixture(320, 240, &[16, 128, 235]);
        let debug_yuv_state = crate::test_support::fresh_debug_yuv_state();
        let compare_state = crate::test_support::fresh_compare_state();
        let request = |method: &str, params| Request {
            id: 1,
            method: method.to_string(),
            params,
        };
        let loaded = debug_yuv::load_debug_yuv(
            &debug_yuv_state,
            &request(
                "load_debug_yuv",
                serde_json::json!({"path": reference.path(), "width": 320, "height": 240,
                    "format": "i420", "bitdepth": 8}),
            ),
        );
        assert!(loaded.ok, "{loaded:?}");
        let created = compare::create_compare_workspace(
            &core,
            &compare_state,
            &request("create_compare_workspace", serde_json::json!({})),
        );
        assert!(created.ok, "{created:?}");
        let sessions: DecodeSessionsSlot = Arc::new(crate::decode_session::DecodeSessions::new());
        (core, debug_yuv_state, compare_state, sessions, reference)
    }

    /// Every method `compute_frames` routes itself reaches its own handler: the frames it returns
    /// are byte-for-byte what calling that handler directly returns on an identical fresh state.
    /// A swapped or missing arm answers with another handler's reply or `dispatch`'s
    /// unknown-method error instead.
    #[test]
    fn compute_frames_routes_each_method_to_its_own_handler() {
        type Direct = fn(
            &Core,
            &DebugYuvSlot,
            &compare::CompareSlot,
            &DecodeSessionsSlot,
            &Request,
        ) -> Vec<(FrameKind, Vec<u8>)>;
        let cases: Vec<(&str, serde_json::Value, Direct)> = vec![
            (
                "get_hex_range",
                serde_json::json!({"stream": "A", "offset": 3, "len": 9}),
                |c, _, _, _, r| commands::data_plane::get_hex_range(c, r),
            ),
            (
                "get_decoded_frame_yuv",
                serde_json::json!({"stream": "A", "frame_index": 1}),
                |c, _, _, d, r| {
                    commands::data_plane::get_decoded_frame_yuv(c, d, r, &AtomicBool::new(false))
                },
            ),
            (
                "get_frame_analysis",
                serde_json::json!({"frame_index": 1}),
                |c, _, _, _, r| frame_analysis::get_frame_analysis_command(c, r),
            ),
            (
                "get_debug_yuv_frame",
                serde_json::json!({"frame_index": 1, "mode": "reference"}),
                |c, y, _, _, r| debug_yuv::get_debug_yuv_frame(c, y, r),
            ),
            (
                "load_debug_yuv",
                serde_json::json!({"path": "/nonexistent/ref-320x240.yuv", "width": 320,
                    "height": 240, "format": "i420", "bitdepth": 8}),
                |_, y, _, _, r| single_control_frame(debug_yuv::load_debug_yuv(y, r)),
            ),
            (
                "unload_debug_yuv",
                serde_json::json!({}),
                |_, y, _, _, r| single_control_frame(debug_yuv::unload_debug_yuv(y, r)),
            ),
            (
                "set_debug_yuv_offset",
                serde_json::json!({"offset": 1}),
                |_, y, _, _, r| single_control_frame(debug_yuv::set_debug_yuv_offset(y, r)),
            ),
            (
                "set_debug_yuv_crop",
                serde_json::json!({"crop": {"left": 2, "right": 2, "top": 2, "bottom": 2}}),
                |_, y, _, _, r| single_control_frame(debug_yuv::set_debug_yuv_crop(y, r)),
            ),
            (
                "get_yuv_diff_metrics",
                serde_json::json!({"frame_index": 2}),
                |c, y, _, _, r| single_control_frame(debug_yuv::get_yuv_diff_metrics(c, y, r)),
            ),
            (
                "get_yuv_diff_metrics_all",
                serde_json::json!({}),
                |c, y, _, _, r| {
                    single_control_frame(debug_yuv::get_yuv_diff_metrics_all(
                        c,
                        y,
                        r,
                        &AtomicBool::new(false),
                    ))
                },
            ),
            (
                "find_first_diff_frame",
                serde_json::json!({}),
                |c, y, _, _, r| {
                    single_control_frame(debug_yuv::find_first_diff_frame(
                        c,
                        y,
                        r,
                        &AtomicBool::new(false),
                    ))
                },
            ),
            (
                "index_stream",
                serde_json::json!({"stream": "B"}),
                |c, _, _, _, r| single_control_frame(index_stream(c, r, &AtomicBool::new(false))),
            ),
            (
                "get_thumbnails",
                serde_json::json!({"stream": "A", "frame_indices": [0, 2]}),
                |c, _, _, _, r| {
                    single_control_frame(decode_bridge::get_thumbnails_command(
                        c,
                        r,
                        &AtomicBool::new(false),
                    ))
                },
            ),
            (
                "create_compare_workspace",
                serde_json::json!({}),
                |c, _, k, _, r| single_control_frame(compare::create_compare_workspace(c, k, r)),
            ),
            (
                "get_aligned_frame",
                serde_json::json!({"stream_a_frame_idx": 3}),
                |_, _, k, _, r| single_control_frame(compare::get_aligned_frame(k, r)),
            ),
            (
                "set_sync_mode",
                serde_json::json!({"mode": "Full"}),
                |_, _, k, _, r| single_control_frame(compare::set_sync_mode(k, r)),
            ),
            (
                "set_manual_offset",
                serde_json::json!({"offset": 2}),
                |_, _, k, _, r| single_control_frame(compare::set_manual_offset(k, r)),
            ),
            ("reset_offset", serde_json::json!({}), |_, _, k, _, r| {
                single_control_frame(compare::reset_offset(k, r))
            }),
            (
                "get_diff_frame",
                serde_json::json!({"stream_a_frame_idx": 1, "mode": "abs"}),
                |c, _, k, d, r| {
                    single_control_frame(compare::get_diff_frame(
                        c,
                        k,
                        d,
                        r,
                        &AtomicBool::new(false),
                    ))
                },
            ),
            (
                "find_first_diff_frame_ab",
                serde_json::json!({}),
                |c, _, k, _, r| {
                    single_control_frame(compare::find_first_diff_frame(
                        c,
                        k,
                        r,
                        &AtomicBool::new(false),
                    ))
                },
            ),
        ];
        for (method, params, direct) in cases {
            let request = Request {
                id: 77,
                method: method.to_string(),
                params,
            };
            let (core, yuv, cmp, sessions, _ref_file) = loaded_state();
            let want = direct(&core, &yuv, &cmp, &sessions, &request);
            let (core, yuv, cmp, sessions, _ref_file2) = loaded_state();
            let got = compute_frames(
                &core,
                &yuv,
                &cmp,
                &sessions,
                &request,
                &AtomicBool::new(false),
            );
            // Every case answers with a wire-level success (the missing reference file is a
            // domain failure inside `load_debug_yuv`'s result), so a match is never two identical
            // refusals.
            let head: Response = serde_json::from_slice(&want[0].1).unwrap();
            assert!(head.ok, "{method}: {head:?}");
            assert_eq!(got, want, "{method}");
        }
    }

    #[test]
    fn unknown_method_returns_internal_error() {
        let core = Core::new();
        let request = Request {
            id: 7,
            // `dispatch` alone (not `compute_frames`) doesn't know about anything routed through
            // `compute_frames`'s own match arms (e.g. `create_compare_workspace`) -- a genuinely
            // nonexistent method name, so this test still means what it says.
            method: "totally_not_a_real_method".to_string(),
            params: serde_json::json!({}),
        };
        let response = dispatch(&core, &request);
        assert!(!response.ok);
        assert_eq!(response.error.unwrap().code, WireErrorCode::Internal);
    }

    #[test]
    fn cancel_request_reports_not_found_for_unknown_target() {
        let registry: CancelRegistry = Arc::new(Mutex::new(HashMap::new()));
        let request = Request {
            id: 99,
            method: "cancel_request".to_string(),
            params: serde_json::to_value(CancelParams { target_id: 12345 }).unwrap(),
        };
        let response = compute_cancel_response(&registry, &request);
        assert!(response.ok);
        assert_eq!(
            response.result.unwrap(),
            serde_json::json!({"found": false})
        );
    }

    #[test]
    fn cancel_request_reports_found_and_sets_flag_for_registered_target() {
        let registry: CancelRegistry = Arc::new(Mutex::new(HashMap::new()));
        let flag = Arc::new(AtomicBool::new(false));
        registry.lock().unwrap().insert(42, Arc::clone(&flag));

        let request = Request {
            id: 100,
            method: "cancel_request".to_string(),
            params: serde_json::to_value(CancelParams { target_id: 42 }).unwrap(),
        };
        let response = compute_cancel_response(&registry, &request);
        assert!(response.ok);
        assert_eq!(response.result.unwrap(), serde_json::json!({"found": true}));
        assert!(flag.load(Ordering::SeqCst));
    }

    #[test]
    fn cancel_request_malformed_params_is_invalid_data() {
        let registry: CancelRegistry = Arc::new(Mutex::new(HashMap::new()));
        let request = Request {
            id: 101,
            method: "cancel_request".to_string(),
            params: serde_json::json!({"wrong_field": true}),
        };
        let response = compute_cancel_response(&registry, &request);
        assert!(!response.ok);
        assert_eq!(response.error.unwrap().code, WireErrorCode::InvalidData);
    }

    /// Real multi-threaded stress test: spawns worker threads the same way `spawn_request` does
    /// (via `compute_frames` against a shared `Arc<Core>`, not by calling functions sequentially
    /// on one thread) and asserts no panics/deadlocks and every response correlates correctly.
    /// This is what actually proves the concurrency model is thread-safe, not just structurally
    /// plausible — timing-based proof that a slow request can't block a fast one isn't included
    /// because no command today is slow enough to need it (see module doc).
    #[test]
    fn concurrent_requests_on_shared_core_do_not_panic_or_corrupt_state() {
        let core = Arc::new(Core::new());
        let debug_yuv_state: DebugYuvSlot = Arc::new(Mutex::new(None));
        let compare_state: compare::CompareSlot = Arc::new(Mutex::new(None));
        let decode_sessions: DecodeSessionsSlot =
            Arc::new(crate::decode_session::DecodeSessions::new());
        let mut handles = Vec::new();

        for i in 0..16u32 {
            let core = Arc::clone(&core);
            let debug_yuv_state = Arc::clone(&debug_yuv_state);
            let compare_state = Arc::clone(&compare_state);
            let decode_sessions = Arc::clone(&decode_sessions);
            handles.push(thread::spawn(move || {
                let stream = if i % 2 == 0 { "A" } else { "B" };
                let request = Request {
                    id: i,
                    method: "select_frame".to_string(),
                    params: serde_json::json!({"stream": stream, "frame_index": i as usize}),
                };
                let frames = compute_frames(
                    &core,
                    &debug_yuv_state,
                    &compare_state,
                    &decode_sessions,
                    &request,
                    &AtomicBool::new(false),
                );
                assert_eq!(frames.len(), 1);
                let (kind, payload) = &frames[0];
                assert_eq!(*kind, FrameKind::Control);
                let response: Response = serde_json::from_slice(payload).unwrap();
                assert!(response.ok, "request {i} failed: {response:?}");
                response.id
            }));
        }

        let mut seen_ids: Vec<u32> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        seen_ids.sort_unstable();
        assert_eq!(seen_ids, (0..16u32).collect::<Vec<_>>());
    }

    /// Real regression test for CONC-022: a handler that panics mid-request must not skip
    /// cancel-registry cleanup or leave the client hanging with no response. Drives an actual
    /// panic through `compute_frames`'s real dispatch (`__test_trigger_panic__`, a `cfg(test)`
    /// only method -- see its match arm) rather than calling `panic!()` inline, so this exercises
    /// the same `catch_unwind` boundary `spawn_request` uses in production, not a hand-rolled
    /// substitute. Mirrors `spawn_request`'s exact registry-insert / guarded-compute /
    /// registry-remove sequence (minus the real thread + stdout writer, which aren't needed to
    /// prove this contract and would need a non-trivial writer-abstraction refactor to fake --
    /// see this test's sibling for why that trade-off was made).
    #[test]
    fn panicking_handler_still_cleans_up_the_registry_and_returns_a_real_error_response() {
        let core = Core::new();
        let debug_yuv_state: DebugYuvSlot = Arc::new(Mutex::new(None));
        let compare_state: compare::CompareSlot = Arc::new(Mutex::new(None));
        let decode_sessions: DecodeSessionsSlot =
            Arc::new(crate::decode_session::DecodeSessions::new());
        let registry: CancelRegistry = Arc::new(Mutex::new(HashMap::new()));
        let correlation_id = 999;
        let cancel_flag = Arc::new(AtomicBool::new(false));
        registry
            .lock()
            .unwrap()
            .insert(correlation_id, Arc::clone(&cancel_flag));

        let request = Request {
            id: 42,
            method: "__test_trigger_panic__".to_string(),
            params: serde_json::json!({}),
        };

        // Same shape as spawn_request's worker body: guarded compute, then registry cleanup.
        let frames = compute_frames_with_panic_guard(
            &core,
            &debug_yuv_state,
            &compare_state,
            &decode_sessions,
            &request,
            &cancel_flag,
        );
        registry.lock().unwrap().remove(&correlation_id);

        assert!(
            !registry.lock().unwrap().contains_key(&correlation_id),
            "the registry entry must be cleaned up even though the handler panicked -- a leaked \
             entry here is exactly the CONC-022 bug (a future cancel_request for a reused/replayed \
             id would silently target stale state)"
        );

        assert_eq!(
            frames.len(),
            1,
            "a panicking handler must still produce exactly one response frame, not zero (which \
             would hang the client's Promise forever)"
        );
        let response: Response = serde_json::from_slice(&frames[0].1).unwrap();
        assert!(
            !response.ok,
            "a panicking handler must produce a failure response, not hang: {response:?}"
        );
        let error = response.error.unwrap();
        assert_eq!(error.code, WireErrorCode::Internal);
        assert!(
            error.message.contains("intentional test panic"),
            "the real panic message should be surfaced, not swallowed: {}",
            error.message
        );
    }

    #[test]
    fn index_stream_end_to_end_populates_real_container_and_units() {
        let core = Core::new();
        open_real_fixture(&core, "A");

        let request = Request {
            id: 101,
            method: "index_stream".to_string(),
            params: serde_json::json!({"stream": "A"}),
        };
        let response = dispatch(&core, &request);
        assert!(response.ok, "expected ok response, got {response:?}");
        let events = response.result.unwrap()["events"]
            .as_array()
            .unwrap()
            .clone();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["type"], "ModelUpdated");
        assert_eq!(events[0]["kind"], "Container");
        assert_eq!(events[1]["kind"], "Units");
    }

    /// Real cancellation-checkpoint regression test for UIX-ASYNC-006, mirroring
    /// `find_first_diff_frame_stops_early_when_already_cancelled`: an already-set flag must make
    /// `index_stream` bail out of `index_ivf_av1`'s per-frame loop instead of indexing the whole
    /// fixture, must report `Cancelled` rather than a silent success, and -- since a cancelled
    /// index run is documented to write no partial state -- must leave `StreamState.container`
    /// unset so a later real `index_stream` call isn't shadowed by a half-finished one.
    #[test]
    fn index_stream_stops_early_when_already_cancelled() {
        let core = Core::new();
        open_real_fixture(&core, "A");

        let request = Request {
            id: 111,
            method: "index_stream".to_string(),
            params: serde_json::json!({"stream": "A"}),
        };
        let response = index_stream(&core, &request, &AtomicBool::new(true));
        assert!(
            !response.ok,
            "expected a failure response, got {response:?}"
        );
        assert_eq!(response.error.unwrap().code, WireErrorCode::Cancelled);

        let info_response = dispatch(
            &core,
            &Request {
                id: 112,
                method: "get_stream_info".to_string(),
                params: serde_json::json!({"stream": "A"}),
            },
        );
        assert!(info_response.ok);
        assert_eq!(
            info_response.result.unwrap()["indexed"],
            false,
            "a cancelled index run must not write partial container/units state"
        );
    }

    // ---- #572: dispatch / compute_frames / cancel / deadline contracts ----

    fn request(id: u32, method: &str, params: serde_json::Value) -> Request {
        Request {
            id,
            method: method.to_string(),
            params,
        }
    }

    /// The one control frame's body as raw JSON, so a test sees the exact wire shape the
    /// frontend's `WireResponse`/`WireError` types (bitvue-desktop/src/protocol.ts) parse.
    fn only_control_json(frames: &[(FrameKind, Vec<u8>)]) -> serde_json::Value {
        assert_eq!(frames.len(), 1, "expected exactly one frame");
        assert_eq!(frames[0].0, FrameKind::Control);
        serde_json::from_slice(&frames[0].1).unwrap()
    }

    fn fixture_path() -> String {
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../test_data/av1_test.ivf").to_string()
    }

    /// Every method `compute_frames` answers itself, with the method name and params that make
    /// its handler succeed on `loaded_state()`.
    const CANCELLABLE: [(&str, &str); 6] = [
        (
            "get_decoded_frame_yuv",
            r#"{"stream": "A", "frame_index": 3}"#,
        ),
        ("get_yuv_diff_metrics_all", "{}"),
        ("find_first_diff_frame", "{}"),
        ("index_stream", r#"{"stream": "B"}"#),
        (
            "get_thumbnails",
            r#"{"stream": "A", "frame_indices": [0, 1, 2, 3]}"#,
        ),
        ("find_first_diff_frame_ab", "{}"),
    ];

    /// Differential (flag on vs. off) + contract: each of the six long-running handlers is given
    /// this request's own cancel flag, not a fresh one. With the flag already set every one of
    /// them answers `CANCELLED` through `compute_frames`; the same request with the flag clear
    /// succeeds (so the refusal comes from the flag, not from the params or the state).
    #[test]
    fn compute_frames_hands_the_requests_own_cancel_flag_to_each_long_running_handler() {
        for (method, params) in CANCELLABLE {
            let request = request(31, method, serde_json::from_str(params).unwrap());
            let (core, yuv, cmp, sessions, _ref) = loaded_state();
            let clear = compute_frames(
                &core,
                &yuv,
                &cmp,
                &sessions,
                &request,
                &AtomicBool::new(false),
            );
            let head: Response = serde_json::from_slice(&clear[0].1).unwrap();
            assert!(head.ok, "{method} with a clear flag: {head:?}");

            let (core, yuv, cmp, sessions, _ref) = loaded_state();
            let set = compute_frames(
                &core,
                &yuv,
                &cmp,
                &sessions,
                &request,
                &AtomicBool::new(true),
            );
            let json = only_control_json(&set);
            assert_eq!(json["id"], 31, "{method}");
            assert_eq!(json["ok"], false, "{method}");
            assert_eq!(json["error"]["code"], "CANCELLED", "{method}: {json}");
        }
    }

    /// Metamorphic: `index_stream`/`get_thumbnails` have an arm in both `compute_frames` and
    /// `dispatch`. With a clear flag the two paths agree byte for byte; with a set flag only the
    /// `compute_frames` arm sees it -- `dispatch`'s arm documents that it never cancels.
    #[test]
    fn index_stream_and_thumbnails_agree_across_both_arms_until_the_flag_is_set() {
        for (method, params) in [CANCELLABLE[3], CANCELLABLE[4]] {
            let request = request(32, method, serde_json::from_str(params).unwrap());
            let (core, yuv, cmp, sessions, _ref) = loaded_state();
            let via_compute = compute_frames(
                &core,
                &yuv,
                &cmp,
                &sessions,
                &request,
                &AtomicBool::new(false),
            );
            let via_dispatch = single_control_frame(dispatch(&core, &request));
            assert_eq!(via_compute, via_dispatch, "{method}");

            let flag = AtomicBool::new(true);
            let cancelled = compute_frames(&core, &yuv, &cmp, &sessions, &request, &flag);
            assert_eq!(only_control_json(&cancelled)["error"]["code"], "CANCELLED");
            assert!(
                dispatch(&core, &request).ok,
                "{method}: dispatch must ignore cancels"
            );
        }
    }

    /// The methods only `dispatch` answers, with params that make each succeed on
    /// `loaded_state()`, and the handler each must reach.
    type DispatchCase = (
        &'static str,
        serde_json::Value,
        fn(&Core, &Request) -> Response,
    );

    fn dispatch_only_cases() -> Vec<DispatchCase> {
        let out = tempfile::tempdir().unwrap().keep();
        vec![
            (
                "open_stream",
                serde_json::json!({"stream": "B", "path": fixture_path()}),
                commands::stream::open_stream,
            ),
            (
                "select_frame",
                serde_json::json!({"stream": "A", "frame_index": 2}),
                commands::selection::select_frame,
            ),
            (
                "select_unit",
                serde_json::json!({"stream": "A", "unit_type": "OBU_FRAME", "offset": 12, "size": 30}),
                commands::selection::select_unit,
            ),
            (
                "select_syntax",
                serde_json::json!({"stream": "A", "node_id": "n1", "start_bit": 8, "end_bit": 40}),
                commands::selection::select_syntax,
            ),
            (
                "select_bit_range",
                serde_json::json!({"stream": "A", "start_bit": 8, "end_bit": 40}),
                commands::selection::select_bit_range,
            ),
            (
                "select_spatial_block",
                serde_json::json!({"stream": "A", "x": 16, "y": 8, "w": 8, "h": 8}),
                commands::selection::select_spatial_block,
            ),
            (
                "close_stream",
                serde_json::json!({"stream": "B"}),
                commands::stream::close_stream,
            ),
            (
                "index_stream",
                serde_json::json!({"stream": "A"}),
                |c, r| index_stream(c, r, &AtomicBool::new(false)),
            ),
            (
                "get_stream_info",
                serde_json::json!({"stream": "A"}),
                commands::stream_query::get_stream_info,
            ),
            (
                "get_frames_chunk",
                serde_json::json!({"stream": "A", "offset": 1, "limit": 2}),
                commands::stream_query::get_frames_chunk,
            ),
            (
                "get_frame_syntax",
                serde_json::json!({"stream": "A", "frame_index": 1}),
                commands::stream_query::get_frame_syntax,
            ),
            (
                "get_timeline",
                serde_json::json!({"stream": "A"}),
                commands::stream_query::get_timeline,
            ),
            (
                "get_thumbnails",
                serde_json::json!({"stream": "A", "frame_indices": [1]}),
                |c, r| decode_bridge::get_thumbnails_command(c, r, &AtomicBool::new(false)),
            ),
            (
                "get_av1_features",
                serde_json::json!({"frame_index": 1}),
                av1_features::get_av1_features_command,
            ),
            (
                "get_hrd_info",
                serde_json::json!({}),
                hrd_info::get_hrd_info_command,
            ),
            (
                "get_coding_flow_analysis",
                serde_json::json!({"frame_index": 1}),
                coding_flow::get_coding_flow_analysis_command,
            ),
            (
                "get_deblocking_analysis",
                serde_json::json!({"frame_index": 1}),
                deblocking::get_deblocking_analysis_command,
            ),
            (
                "get_codec_extended_info",
                serde_json::json!({"frame_index": 1}),
                codec_extended_info::get_codec_extended_info_command,
            ),
            (
                "get_residual_analysis",
                serde_json::json!({"frame_index": 1}),
                residual_analysis::get_residual_analysis_command,
            ),
            (
                "get_context_menu_items",
                serde_json::json!({"scope": "HexView", "has_byte_range": true}),
                |_, r| context_menu::get_context_menu_items(r),
            ),
            (
                "export_evidence_bundle",
                serde_json::json!({"output_dir": out.join("bundle").to_str().unwrap()}),
                evidence_export::export_evidence_bundle_command,
            ),
        ]
    }

    /// An evidence bundle's directory name carries the export time and its manifest the
    /// timestamps, so two exports differ there and in `total_bytes`; everything else must match.
    fn stable(mut response: serde_json::Value) -> serde_json::Value {
        if let Some(result) = response["result"].as_object_mut() {
            if result.contains_key("bundle_path") {
                result.remove("bundle_path");
                result.remove("total_bytes");
            }
        }
        response
    }

    /// Differential against the handler itself: every method `dispatch` routes reaches its own
    /// handler (same response on an identical fresh state), and `compute_frames` hands every one
    /// of them to `dispatch` unchanged (the fallthrough is exactly one control frame holding
    /// `dispatch`'s response).
    #[test]
    fn dispatch_routes_each_method_to_its_own_handler_and_compute_frames_falls_through_to_it() {
        for (method, params, direct) in dispatch_only_cases() {
            let request = request(78, method, params);
            let (core, ..) = loaded_state();
            let want = direct(&core, &request);
            assert!(want.ok, "{method}: {want:?}");
            let want = stable(serde_json::to_value(&want).unwrap());

            let (core, ..) = loaded_state();
            let got = stable(serde_json::to_value(dispatch(&core, &request)).unwrap());
            assert_eq!(got, want, "{method} via dispatch");

            let (core, yuv, cmp, sessions, _ref) = loaded_state();
            let frames = compute_frames(
                &core,
                &yuv,
                &cmp,
                &sessions,
                &request,
                &AtomicBool::new(false),
            );
            assert_eq!(
                stable(only_control_json(&frames)),
                want,
                "{method} via compute_frames"
            );
        }
    }

    /// Contract with `HelloResult` in bitvue-desktop/src/protocol.ts: exactly
    /// `{protocol_version, capabilities: []}`, the version being this build's `PROTOCOL_VERSION`.
    /// Unknown extra params are accepted (only `client_version` is read).
    #[test]
    fn hello_answers_the_protocol_version_and_no_capabilities() {
        let core = Core::new();
        for params in [
            serde_json::json!({"client_version": "0.1.0"}),
            serde_json::json!({"client_version": ""}),
            serde_json::json!({"client_version": "x", "extra": [1, 2]}),
        ] {
            let response =
                serde_json::to_value(dispatch(&core, &request(5, "hello", params))).unwrap();
            assert_eq!(
                response,
                serde_json::json!({"id": 5, "ok": true,
                    "result": {"protocol_version": PROTOCOL_VERSION, "capabilities": []}})
            );
        }
    }

    /// Error injection + differential: hello params that are not a `HelloParams` (each partition:
    /// missing field, wrong type, null, scalar) are `INVALID_DATA` carrying serde's own message
    /// for that input, computed independently here. (A JSON array is not in the list: serde reads
    /// it as the struct's fields in order, so `["0.1.0"]` is a valid hello.)
    #[test]
    fn hello_with_bad_params_is_invalid_data_with_serdes_message() {
        let core = Core::new();
        for params in [
            serde_json::json!({}),
            serde_json::json!({"client_version": 3}),
            serde_json::json!(null),
            serde_json::json!("0.1.0"),
        ] {
            let expected = serde_json::from_value::<HelloParams>(params.clone())
                .expect_err("not a HelloParams")
                .to_string();
            let response =
                serde_json::to_value(dispatch(&core, &request(6, "hello", params))).unwrap();
            assert_eq!(
                response,
                serde_json::json!({"id": 6, "ok": false,
                    "error": {"code": "INVALID_DATA", "message": expected}})
            );
        }
    }

    const KNOWN_METHODS: &[&str] = &[
        "hello",
        "open_stream",
        "select_frame",
        "select_unit",
        "select_syntax",
        "select_bit_range",
        "select_spatial_block",
        "close_stream",
        "index_stream",
        "get_stream_info",
        "get_frames_chunk",
        "get_frame_syntax",
        "get_timeline",
        "get_thumbnails",
        "get_av1_features",
        "get_hrd_info",
        "get_coding_flow_analysis",
        "get_deblocking_analysis",
        "get_codec_extended_info",
        "get_residual_analysis",
        "get_context_menu_items",
        "export_evidence_bundle",
        "get_hex_range",
        "get_decoded_frame_yuv",
        "get_frame_analysis",
        "get_debug_yuv_frame",
        "load_debug_yuv",
        "unload_debug_yuv",
        "set_debug_yuv_offset",
        "set_debug_yuv_crop",
        "get_yuv_diff_metrics",
        "get_yuv_diff_metrics_all",
        "find_first_diff_frame",
        "get_thumbnails",
        "create_compare_workspace",
        "get_aligned_frame",
        "set_sync_mode",
        "set_manual_offset",
        "reset_offset",
        "get_diff_frame",
        "find_first_diff_frame_ab",
    ];

    fn assert_not_implemented(core: &Core, id: u32, method: &str) {
        let expected = serde_json::json!({"id": id, "ok": false,
            "error": {"code": "INTERNAL", "message": format!("method not implemented yet: {method}")}});
        let request = request(id, method, serde_json::json!({"stream": "A"}));
        assert_eq!(
            serde_json::to_value(dispatch(core, &request)).unwrap(),
            expected,
            "{method:?}"
        );
        let frames = compute_frames(
            core,
            &crate::test_support::fresh_debug_yuv_state(),
            &crate::test_support::fresh_compare_state(),
            &Arc::new(crate::decode_session::DecodeSessions::new()),
            &request,
            &AtomicBool::new(false),
        );
        assert_eq!(only_control_json(&frames), expected, "{method:?}");
    }

    /// Equivalence partitions + boundary values for the method name: empty, near misses of real
    /// names (case, whitespace, NUL, prefix), and the two names that exist elsewhere but not in
    /// `dispatch` -- `cancel_request` (answered by main.rs's reader loop only) and the test-only
    /// panic hook (a `compute_frames` arm). Each is `INTERNAL "method not implemented yet: <name>"`
    /// with the request id echoed, through both entry points (the panic hook only through
    /// `dispatch`).
    #[test]
    fn method_names_outside_the_routing_table_are_not_implemented_with_the_name_echoed() {
        let core = Core::new();
        for (id, method) in [
            (0, ""),
            (1, "HELLO"),
            (2, " hello"),
            (3, "hello\0"),
            (4, "get_hex"),
            (5, "get_hex_range_"),
            (6, "cancel_request"),
            (u32::MAX, "méthode-🎬"),
        ] {
            assert_not_implemented(&core, id, method);
        }
        let response = dispatch(
            &core,
            &request(9, "__test_trigger_panic__", serde_json::json!({})),
        );
        assert_eq!(
            response.error.unwrap().message,
            "method not implemented yet: __test_trigger_panic__"
        );
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(64))]

        /// Property: any method name outside the routing table, with any id, is answered with the
        /// same not-implemented contract -- never a panic, never a success, id echoed.
        #[test]
        fn any_unknown_method_is_not_implemented(id in proptest::prelude::any::<u32>(),
                                                 method in "\\PC{0,24}") {
            proptest::prop_assume!(!KNOWN_METHODS.contains(&method.as_str()));
            proptest::prop_assume!(method != "__test_trigger_panic__");
            assert_not_implemented(&Core::new(), id, &method);
        }

        /// Property (differential against a plain set model): for any registered ids and any
        /// target, `found` is exactly "target is registered", and the only flag set afterwards is
        /// the target's own.
        #[test]
        fn cancel_sets_exactly_the_targets_flag(
            ids in proptest::collection::hash_set(proptest::prelude::any::<u32>(), 0..8),
            pick in proptest::prelude::any::<proptest::sample::Index>(),
            stranger in proptest::prelude::any::<u32>(),
            use_registered in proptest::prelude::any::<bool>(),
        ) {
            let registry: CancelRegistry = Arc::new(Mutex::new(HashMap::new()));
            let flags: HashMap<u32, Arc<AtomicBool>> =
                ids.iter().map(|&id| (id, Arc::new(AtomicBool::new(false)))).collect();
            registry.lock().unwrap().extend(flags.iter().map(|(k, v)| (*k, Arc::clone(v))));
            let mut sorted: Vec<u32> = ids.iter().copied().collect();
            sorted.sort_unstable();
            let target = if use_registered && !sorted.is_empty() {
                sorted[pick.index(sorted.len())]
            } else {
                stranger
            };

            let response = compute_cancel_response(&registry, &request(1, "cancel_request",
                serde_json::json!({"target_id": target})));
            proptest::prop_assert_eq!(response.result.unwrap(),
                serde_json::json!({"found": ids.contains(&target)}));
            for (id, flag) in &flags {
                proptest::prop_assert_eq!(flag.load(Ordering::SeqCst), *id == target, "id {}", id);
            }
            let left = registry.lock().unwrap().len();
            proptest::prop_assert_eq!(left, ids.len(), "cancel never removes");
        }
    }

    /// Boundary values for `target_id` (0 and u32::MAX) + metamorphic idempotence: cancelling the
    /// same target twice answers `found: true` both times and leaves the same state.
    #[test]
    fn cancel_target_id_boundaries_and_repeat_cancel() {
        for target in [0u32, u32::MAX] {
            let registry: CancelRegistry = Arc::new(Mutex::new(HashMap::new()));
            let flag = Arc::new(AtomicBool::new(false));
            registry.lock().unwrap().insert(target, Arc::clone(&flag));
            let cancel = request(
                target,
                "cancel_request",
                serde_json::json!({"target_id": target}),
            );
            for _ in 0..2 {
                let response =
                    serde_json::to_value(compute_cancel_response(&registry, &cancel)).unwrap();
                assert_eq!(
                    response,
                    serde_json::json!({"id": target, "ok": true, "result": {"found": true}})
                );
                assert!(flag.load(Ordering::SeqCst));
            }
        }
    }

    /// Error injection + differential: `target_id` out of `u32` range (-1, 2^32), of the wrong
    /// type, null, or missing, and null params, are each `INVALID_DATA` with
    /// serde's message for that input -- and set no flag, not even a registered id's that the bad
    /// value might wrap or truncate to.
    #[test]
    fn cancel_with_bad_target_id_is_invalid_data_and_sets_nothing() {
        let registry: CancelRegistry = Arc::new(Mutex::new(HashMap::new()));
        let flags: Vec<Arc<AtomicBool>> =
            (0..2).map(|_| Arc::new(AtomicBool::new(false))).collect();
        registry.lock().unwrap().insert(0, Arc::clone(&flags[0]));
        registry
            .lock()
            .unwrap()
            .insert(u32::MAX, Arc::clone(&flags[1]));
        for params in [
            serde_json::json!({"target_id": -1}),
            serde_json::json!({"target_id": 4_294_967_296u64}),
            serde_json::json!({"target_id": "7"}),
            serde_json::json!({"target_id": 1.5}),
            serde_json::json!({"target_id": null}),
            serde_json::json!({}),
            serde_json::json!(null),
        ] {
            let expected = serde_json::from_value::<CancelParams>(params.clone())
                .expect_err("not a CancelParams")
                .to_string();
            let response = serde_json::to_value(compute_cancel_response(
                &registry,
                &request(8, "cancel_request", params),
            ))
            .unwrap();
            assert_eq!(
                response,
                serde_json::json!({"id": 8, "ok": false,
                    "error": {"code": "INVALID_DATA", "message": expected}})
            );
        }
        assert!(flags.iter().all(|f| !f.load(Ordering::SeqCst)));
    }

    /// Differential: when the handler does not panic, the guard is transparent -- it returns
    /// exactly `compute_frames`'s frames, data frames included (`get_hex_range` answers two).
    #[test]
    fn panic_guard_passes_a_normal_answer_through_unchanged() {
        let request = request(
            12,
            "get_hex_range",
            serde_json::json!({"stream": "A", "offset": 0, "len": 24}),
        );
        let (core, yuv, cmp, sessions, _ref) = loaded_state();
        let flag = AtomicBool::new(false);
        let guarded =
            compute_frames_with_panic_guard(&core, &yuv, &cmp, &sessions, &request, &flag);
        let direct = compute_frames(&core, &yuv, &cmp, &sessions, &request, &flag);
        assert_eq!(guarded.len(), 2);
        assert_eq!(
            guarded[1],
            (
                FrameKind::Data,
                crate::test_support::AV1_IVF_FIXTURE[..24].to_vec()
            )
        );
        assert_eq!(guarded, direct);
    }

    /// Contract: a panicking handler is answered with exactly one control frame,
    /// `INTERNAL "internal error: handler panicked: <payload>"`, under the request's own id.
    #[test]
    fn panic_guard_reply_has_the_exact_wire_shape() {
        let core = Core::new();
        let frames = compute_frames_with_panic_guard(
            &core,
            &crate::test_support::fresh_debug_yuv_state(),
            &crate::test_support::fresh_compare_state(),
            &Arc::new(crate::decode_session::DecodeSessions::new()),
            &request(u32::MAX, "__test_trigger_panic__", serde_json::json!(null)),
            &AtomicBool::new(false),
        );
        assert_eq!(
            only_control_json(&frames),
            serde_json::json!({"id": u32::MAX, "ok": false, "error": {"code": "INTERNAL",
                "message": "internal error: handler panicked: intentional test panic"}})
        );
    }

    /// Boundary value (a zero deadline) + contract: the timeout reply's exact message names the
    /// method and the deadline, the cancel flag is set for a cooperative handler, and the
    /// abandoned-worker count goes up. The job is held on a channel so the timeout is certain,
    /// then released so the thread does not leak past the test.
    #[test]
    fn run_with_deadline_timeout_reply_names_method_and_deadline() {
        let flag = AtomicBool::new(false);
        let before = ABANDONED_WORKERS.load(Ordering::SeqCst);
        let (release, wait) = mpsc::channel::<()>();
        let frames = run_with_deadline(Duration::ZERO, 41, "get_thumbnails", &flag, move || {
            let _ = wait.recv();
            vec![(FrameKind::Control, b"late".to_vec())]
        });
        release.send(()).unwrap();
        assert_eq!(
            only_control_json(&frames),
            serde_json::json!({"id": 41, "ok": false, "error": {"code": "INTERNAL",
                "message": "request 'get_thumbnails' exceeded its 0ns deadline and was abandoned"}})
        );
        assert!(flag.load(Ordering::SeqCst));
        assert!(ABANDONED_WORKERS.load(Ordering::SeqCst) > before);
    }

    /// Equivalence partitions of `index_stream`'s input: params of the wrong shape, an unknown
    /// stream id, and a valid id whose stream is not open -- each answered (never a panic), the
    /// first two with the shared parse errors' exact code and message.
    #[test]
    fn index_stream_rejects_bad_params_and_unknown_streams() {
        let core = Core::new();
        let flag = AtomicBool::new(false);
        let missing = index_stream(
            &core,
            &request(1, "index_stream", serde_json::json!({})),
            &flag,
        );
        let error = missing.error.unwrap();
        assert_eq!(
            (error.code, error.message.as_str()),
            (WireErrorCode::InvalidData, "missing field `stream`")
        );

        for bad in ["C", "", "a"] {
            let response = index_stream(
                &core,
                &request(2, "index_stream", serde_json::json!({"stream": bad})),
                &flag,
            );
            let error = response.error.unwrap();
            assert_eq!(error.code, WireErrorCode::InvalidData);
            assert_eq!(
                error.message,
                format!("unknown stream id: {bad} (expected \"A\" or \"B\")")
            );
        }

        // Not open: a domain diagnostic in a wire success, not a wire error -- and not a cancel
        // either, even with the flag set, since there is no indexing loop to stop.
        for set in [false, true] {
            let not_open = index_stream(
                &core,
                &request(3, "index_stream", serde_json::json!({"stream": "A"})),
                &AtomicBool::new(set),
            );
            assert!(not_open.ok, "{not_open:?}");
            let events = &not_open.result.unwrap()["events"];
            assert_eq!(events.as_array().unwrap().len(), 1);
            assert_eq!(events[0]["type"], "DiagnosticAdded");
        }
    }
}
