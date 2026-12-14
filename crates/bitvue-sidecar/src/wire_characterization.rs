//! Characterization of the sidecar's wire error replies (#556). Pins, byte for byte, the control
//! frame every command answers with when its params fail to parse, its stream id is unknown, or
//! its stream is not open -- captured on the pre-refactor code, so that moving the shared
//! parse/stream-bytes boilerplate into `command_support` provably changes nothing on the wire.
//! Goldens live in `wire_characterization.golden`, one `method|scenario|reply` line each.
//! Regenerate (only on purpose) with `BITVUE_DUMP_GOLDEN=1`.

use crate::request_dispatch::compute_frames;
use crate::test_support::{fresh_compare_state, fresh_debug_yuv_state};
use bitvue_engine::Core;
use bitvue_protocol::{FrameKind, Request};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

const GOLDEN: &str = include_str!("wire_characterization.golden");

/// Every method that parses params, in a stable order.
const PARAM_METHODS: &[&str] = &[
    "hello",
    "open_stream",
    "close_stream",
    "select_frame",
    "select_unit",
    "select_syntax",
    "select_bit_range",
    "select_spatial_block",
    "index_stream",
    "get_stream_info",
    "get_frames_chunk",
    "get_frame_syntax",
    "get_timeline",
    "get_hex_range",
    "get_decoded_frame_yuv",
    "get_thumbnails",
    "get_frame_analysis",
    "get_av1_features",
    "get_coding_flow_analysis",
    "get_deblocking_analysis",
    "get_codec_extended_info",
    "get_residual_analysis",
    "get_context_menu_items",
    "export_evidence_bundle",
    "load_debug_yuv",
    "set_debug_yuv_offset",
    "set_debug_yuv_crop",
    "get_yuv_diff_metrics",
    "get_debug_yuv_frame",
    "get_aligned_frame",
    "set_sync_mode",
    "set_manual_offset",
    "get_diff_frame",
];

/// Methods that read stream bytes (stream A, or the `stream` param) and so can answer
/// "stream not open".
const BYTE_METHODS: &[&str] = &[
    "get_hex_range",
    "get_decoded_frame_yuv",
    "get_thumbnails",
    "get_frame_analysis",
    "get_av1_features",
    "get_hrd_info",
    "get_coding_flow_analysis",
    "get_deblocking_analysis",
    "get_codec_extended_info",
    "get_residual_analysis",
];

fn call(core: &Core, method: &str, params: serde_json::Value) -> String {
    let request = Request {
        id: 9,
        method: method.to_string(),
        params,
    };
    let frames = compute_frames(
        core,
        &fresh_debug_yuv_state(),
        &fresh_compare_state(),
        &Arc::new(crate::decode_session::DecodeSessions::new()),
        &request,
        &AtomicBool::new(false),
    );
    assert_eq!(frames.len(), 1, "{method}: error replies are one frame");
    assert_eq!(frames[0].0, FrameKind::Control);
    String::from_utf8(frames[0].1.clone()).unwrap()
}

fn all_lines() -> Vec<String> {
    let core = Core::new();
    let mut lines = Vec::new();
    for m in PARAM_METHODS {
        for (tag, params) in [
            ("junk-string", serde_json::json!("junk")),
            ("empty-object", serde_json::json!({})),
            (
                "wrong-type",
                serde_json::json!({"stream": 5, "frame_index": "x"}),
            ),
        ] {
            lines.push(format!("{m}|{tag}|{}", call(&core, m, params)));
        }
    }
    let valid = serde_json::json!({
        "stream": "A", "frame_index": 0, "offset": 0, "len": 4, "frame_indices": [0]
    });
    for m in BYTE_METHODS {
        lines.push(format!("{m}|not-open|{}", call(&core, m, valid.clone())));
        let mut bad = valid.clone();
        bad["stream"] = serde_json::json!("C");
        lines.push(format!("{m}|bad-stream-id|{}", call(&core, m, bad)));
    }
    lines
}

#[test]
fn wire_error_replies_match_golden() {
    let actual = all_lines();
    if std::env::var_os("BITVUE_DUMP_GOLDEN").is_some() {
        std::fs::write(
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/wire_characterization.golden"
            ),
            actual.join("\n") + "\n",
        )
        .unwrap();
        return;
    }
    let golden: Vec<&str> = GOLDEN.lines().collect();
    assert_eq!(golden.len(), actual.len(), "case count changed");
    for (g, a) in golden.iter().zip(&actual) {
        assert_eq!(g, a);
    }
}

const PATHS_GOLDEN: &str = include_str!("wire_characterization_paths.golden");

/// FNV-1a 64: a hash that is fixed by definition, unlike `DefaultHasher`, so large success
/// payloads can be pinned by length + hash across toolchains.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Replaces the OS-specific text of every io error in a reply (`No such file or directory (os
/// error 2)` on Unix, `The system cannot find the path specified. (os error 3)` on Windows) with
/// `<os error>`: the text from the last `": "` before `(os error N)` through its `)`.
fn mask_os_errors(text: &str) -> String {
    const MARK: &str = "(os error ";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(MARK) {
        let close = at + rest[at..].find(')').unwrap() + 1;
        let start = rest[..at].rfind(": ").map_or(at, |i| i + 2);
        out.push_str(&rest[..start]);
        out.push_str("<os error>");
        rest = &rest[close..];
    }
    out.push_str(rest);
    out
}

/// A control frame's text with OS error text masked ([`mask_os_errors`]) and every non-integer number rounded to 12 significant
/// digits (other bytes untouched, so key order stays pinned): the last digits of `log10`-based
/// metrics (PSNR) differ between libm implementations (macOS vs Linux glibc).
fn normalized(bytes: &[u8]) -> String {
    let text = mask_os_errors(std::str::from_utf8(bytes).unwrap());
    let text = text.as_str();
    let mut out = String::with_capacity(text.len());
    let mut in_string = false;
    let mut escaped = false;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if in_string {
            out.push(c);
            match (escaped, c) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => in_string = false,
                _ => {}
            }
        } else if c == '"' {
            in_string = true;
            out.push(c);
        } else if c == '-' || c.is_ascii_digit() {
            let mut end = i + c.len_utf8();
            while let Some(&(j, d)) = chars.peek() {
                if d.is_ascii_digit() || matches!(d, '.' | 'e' | 'E' | '+' | '-') {
                    end = j + 1;
                    chars.next();
                } else {
                    break;
                }
            }
            let token = &text[i..end];
            if token.contains(['.', 'e', 'E']) {
                let rounded: f64 = format!("{:.11e}", token.parse::<f64>().unwrap())
                    .parse()
                    .unwrap();
                out.push_str(&rounded.to_string());
            } else {
                out.push_str(token);
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// One reply, every frame: a control frame (floats rounded, OS error text masked, see
/// [`normalized`]) up to 400 bytes verbatim, anything larger (and every data frame) as
/// kind/length/hash.
fn describe(frames: &[(FrameKind, Vec<u8>)]) -> String {
    frames
        .iter()
        .map(|(kind, bytes)| match kind {
            FrameKind::Control => {
                let text = normalized(bytes);
                if text.len() <= 400 {
                    text
                } else {
                    format!("{kind:?}:{}:{:016x}", text.len(), fnv1a(text.as_bytes()))
                }
            }
            _ => format!("{kind:?}:{}:{:016x}", bytes.len(), fnv1a(bytes)),
        })
        .collect::<Vec<_>>()
        .join(" + ")
}

/// Shared state a session of requests runs against, so scenarios can build on each other
/// (load a debug YUV, open streams, create a compare workspace).
struct Session {
    core: Core,
    debug_yuv: crate::DebugYuvSlot,
    compare: crate::compare::CompareSlot,
    sessions: crate::DecodeSessionsSlot,
    lines: Vec<String>,
}

impl Session {
    fn new() -> Self {
        Session {
            core: Core::new(),
            debug_yuv: fresh_debug_yuv_state(),
            compare: fresh_compare_state(),
            sessions: Arc::new(crate::decode_session::DecodeSessions::new()),
            lines: Vec::new(),
        }
    }

    fn run(&mut self, tag: &str, method: &str, params: serde_json::Value, cancelled: bool) {
        let request = Request {
            id: 9,
            method: method.to_string(),
            params,
        };
        let frames = compute_frames(
            &self.core,
            &self.debug_yuv,
            &self.compare,
            &self.sessions,
            &request,
            &AtomicBool::new(cancelled),
        );
        self.lines
            .push(format!("{method}|{tag}|{}", describe(&frames)));
    }

    fn ok(&mut self, tag: &str, method: &str, params: serde_json::Value) {
        self.run(tag, method, params, false);
    }

    fn cancelled(&mut self, tag: &str, method: &str, params: serde_json::Value) {
        self.run(tag, method, params, true);
    }
}

/// Requests that reach past params parsing: every handler's success reply and every error branch
/// the wire can reach (frame not found, out of range, cancelled, nothing loaded / no workspace /
/// stream A closed, unknown method), in one fixed sequence.
fn path_lines() -> Vec<String> {
    use serde_json::json;
    let mut s = Session::new();
    let crop = json!({"crop": {"left": 0, "right": 0, "top": 0, "bottom": 0}});
    let frame0 = json!({"frame_index": 0});

    // Nothing open, nothing loaded.
    s.ok("unknown", "no_such_method", json!({}));
    s.ok("none-loaded", "set_debug_yuv_offset", json!({"offset": 1}));
    s.ok("none-loaded", "set_debug_yuv_crop", crop.clone());
    s.ok("none-loaded", "get_yuv_diff_metrics", frame0.clone());
    s.ok("none-loaded", "get_yuv_diff_metrics_all", json!({}));
    s.ok("none-loaded", "find_first_diff_frame", json!({}));
    s.ok(
        "none-loaded",
        "get_debug_yuv_frame",
        json!({"frame_index": 0, "mode": "decoded"}),
    );
    s.ok("unloaded", "unload_debug_yuv", json!({}));
    for (m, p) in [
        ("get_aligned_frame", json!({"stream_a_frame_idx": 0})),
        ("set_sync_mode", json!({"mode": "off"})),
        ("set_manual_offset", json!({"offset": 1})),
        ("reset_offset", json!({})),
        (
            "get_diff_frame",
            json!({"stream_a_frame_idx": 0, "mode": "abs"}),
        ),
        ("find_first_diff_frame_ab", json!({})),
        ("create_compare_workspace", json!({})),
    ] {
        s.ok("no-workspace", m, p);
    }
    s.ok(
        "not-open",
        "get_frame_syntax",
        json!({"stream": "A", "frame_index": 0}),
    );
    s.ok("not-open", "get_timeline", json!({"stream": "A"}));
    s.ok("not-open", "get_stream_info", json!({"stream": "A"}));
    s.ok(
        "not-open",
        "get_frames_chunk",
        json!({"stream": "A", "offset": 0, "limit": 2}),
    );
    // A regular file as the parent: directory creation fails on every OS (`/dev/null/..` does not
    // fail on Windows). The OS error text is masked by `describe`.
    let not_a_dir = tempfile::NamedTempFile::new().unwrap();
    s.ok(
        "bad-dir",
        "export_evidence_bundle",
        json!({"output_dir": not_a_dir.path().join("bitvue-not-a-dir")}),
    );
    s.ok(
        "missing-file",
        "load_debug_yuv",
        json!({"path": "/nonexistent/bitvue.yuv", "width": 320, "height": 240,
               "format": "i420", "bitdepth": 8}),
    );
    s.ok("ok", "hello", json!({"client_version": "0.0.0"}));

    // A debug YUV the size of the fixture, stream A not open yet.
    let reference = crate::test_support::write_i420_fixture(320, 240, &[16, 128, 235]);
    let load = json!({"path": reference.path().to_str().unwrap(), "width": 320,
                      "height": 240, "format": "i420", "bitdepth": 8});
    s.ok("ok", "load_debug_yuv", load.clone());
    s.ok("ok", "set_debug_yuv_offset", json!({"offset": 0}));
    s.ok("ok", "set_debug_yuv_crop", crop.clone());
    s.ok(
        "too-big",
        "set_debug_yuv_crop",
        json!({"crop": {"left": 320, "right": 0, "top": 0, "bottom": 0}}),
    );
    s.ok("a-not-open", "get_yuv_diff_metrics", frame0.clone());
    s.ok("a-not-open", "get_yuv_diff_metrics_all", json!({}));
    s.ok("a-not-open", "find_first_diff_frame", json!({}));
    s.ok(
        "a-not-open",
        "get_debug_yuv_frame",
        json!({"frame_index": 0, "mode": "decoded"}),
    );

    // Both streams open and indexed.
    let _fixtures = crate::test_support::open_and_index_real_fixture_as_both_streams(&s.core);
    let far = json!({"stream": "A", "frame_index": 100_000, "frame_indices": [100_000]});
    for m in [
        "get_frame_analysis",
        "get_av1_features",
        "get_coding_flow_analysis",
        "get_deblocking_analysis",
        "get_codec_extended_info",
        "get_residual_analysis",
        "get_hrd_info",
        "get_frame_syntax",
        "get_decoded_frame_yuv",
        "get_thumbnails",
    ] {
        s.ok(
            "ok",
            m,
            json!({"stream": "A", "frame_index": 0, "frame_indices": [0]}),
        );
        s.ok("far-frame", m, far.clone());
    }
    s.cancelled(
        "cancelled",
        "get_decoded_frame_yuv",
        json!({"stream": "A", "frame_index": 3}),
    );
    s.cancelled(
        "cancelled",
        "get_thumbnails",
        json!({"stream": "A", "frame_indices": [0]}),
    );
    s.ok(
        "zero-width",
        "get_thumbnails",
        json!({"stream": "A", "frame_indices": [0], "target_width": 0}),
    );
    s.ok(
        "ok",
        "get_hex_range",
        json!({"stream": "B", "offset": 0, "len": 16}),
    );
    s.ok(
        "past-end",
        "get_hex_range",
        json!({"stream": "A", "offset": 0, "len": 1_000_000_000}),
    );
    s.ok("ok", "get_timeline", json!({"stream": "A"}));
    s.ok("ok", "get_stream_info", json!({"stream": "A"}));
    s.ok(
        "ok",
        "get_frames_chunk",
        json!({"stream": "A", "offset": 0, "limit": 2}),
    );
    s.cancelled("cancelled", "index_stream", json!({"stream": "A"}));
    s.ok("ok", "index_stream", json!({"stream": "A"}));
    s.ok(
        "ok",
        "select_frame",
        json!({"stream": "A", "frame_index": 1}),
    );
    s.ok(
        "ok",
        "get_context_menu_items",
        json!({"scope": "Player", "has_selection": true}),
    );

    // Debug YUV against an open stream A.
    s.ok("ok", "get_yuv_diff_metrics", frame0.clone());
    s.ok(
        "far-frame",
        "get_yuv_diff_metrics",
        json!({"frame_index": 100_000}),
    );
    s.ok(
        "ok",
        "get_debug_yuv_frame",
        json!({"frame_index": 0, "mode": "diff", "amplify": 4}),
    );
    s.ok(
        "bad-mode",
        "get_debug_yuv_frame",
        json!({"frame_index": 0, "mode": "nope"}),
    );
    s.ok("ok", "find_first_diff_frame", json!({}));
    s.cancelled("cancelled", "find_first_diff_frame", json!({}));
    s.ok("ok", "get_yuv_diff_metrics_all", json!({}));
    s.cancelled("cancelled", "get_yuv_diff_metrics_all", json!({}));

    // Compare workspace over A = B.
    s.ok("ok", "create_compare_workspace", json!({}));
    s.ok("ok", "get_aligned_frame", json!({"stream_a_frame_idx": 0}));
    s.ok("ok", "set_manual_offset", json!({"offset": 0}));
    s.ok("ok", "set_sync_mode", json!({"mode": "Off"}));
    s.ok("ok", "reset_offset", json!({}));
    s.ok(
        "ok",
        "get_diff_frame",
        json!({"stream_a_frame_idx": 0, "stream_b_frame_idx": 0, "mode": "abs"}),
    );
    s.cancelled(
        "cancelled",
        "get_diff_frame",
        json!({"stream_a_frame_idx": 1, "stream_b_frame_idx": 1, "mode": "abs"}),
    );
    s.ok("ok", "find_first_diff_frame_ab", json!({}));
    s.cancelled("cancelled", "find_first_diff_frame_ab", json!({}));

    // Stream A closed under a live workspace and a loaded debug YUV.
    s.ok("ok", "close_stream", json!({"stream": "A"}));
    s.ok(
        "a-closed",
        "get_diff_frame",
        json!({"stream_a_frame_idx": 2, "stream_b_frame_idx": 2, "mode": "abs"}),
    );
    s.ok("a-closed", "find_first_diff_frame_ab", json!({}));
    s.ok(
        "a-closed",
        "get_yuv_diff_metrics",
        json!({"frame_index": 2}),
    );
    s.ok("a-closed", "find_first_diff_frame", json!({}));
    s.ok(
        "a-closed",
        "get_decoded_frame_yuv",
        json!({"stream": "A", "frame_index": 2}),
    );
    s.ok("a-closed", "get_frame_analysis", json!({"frame_index": 2}));

    // Stream A reopened with bytes the analyses cannot use.
    let headerless = crate::test_support::ivf_of_chunks(&[b"abc"]);
    let _fixture = crate::test_support::open_fixture_bytes(&s.core, "A", &headerless);
    for m in ["get_hrd_info", "get_frame_analysis", "get_av1_features"] {
        s.ok("no-sequence-header", m, frame0.clone());
    }
    let _fixture = crate::test_support::open_fixture_bytes(&s.core, "A", b"not an ivf file");
    for m in ["get_hrd_info", "get_codec_extended_info"] {
        s.ok("not-ivf", m, frame0.clone());
    }
    drop(reference);
    s.lines
}

/// `cancel_request` is answered by the reader loop, not `compute_frames`.
fn cancel_lines() -> Vec<String> {
    let registry = crate::request_dispatch::CancelRegistry::default();
    let flag = Arc::new(AtomicBool::new(false));
    registry.lock().unwrap().insert(5, Arc::clone(&flag));
    let mut lines = Vec::new();
    for (tag, params) in [
        ("junk-string", serde_json::json!("junk")),
        ("empty-object", serde_json::json!({})),
        ("wrong-type", serde_json::json!({"target_id": "x"})),
        ("absent", serde_json::json!({"target_id": 6})),
        ("found", serde_json::json!({"target_id": 5})),
    ] {
        let request = Request {
            id: 9,
            method: "cancel_request".to_string(),
            params,
        };
        let response = crate::request_dispatch::compute_cancel_response(&registry, &request);
        lines.push(format!(
            "cancel_request|{tag}|{}",
            serde_json::to_string(&response).unwrap()
        ));
    }
    assert!(flag.load(std::sync::atomic::Ordering::SeqCst));
    lines
}

#[test]
fn wire_path_replies_match_golden() {
    let mut actual = path_lines();
    actual.extend(cancel_lines());
    if std::env::var_os("BITVUE_DUMP_GOLDEN").is_some() {
        std::fs::write(
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/wire_characterization_paths.golden"
            ),
            actual.join("\n") + "\n",
        )
        .unwrap();
        return;
    }
    let golden: Vec<&str> = PATHS_GOLDEN.lines().collect();
    assert_eq!(golden.len(), actual.len(), "case count changed");
    let mismatches: Vec<String> = golden
        .iter()
        .zip(&actual)
        .filter(|(g, a)| **g != a.as_str())
        .map(|(g, a)| format!("golden: {g}\nactual: {a}"))
        .collect();
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n\n"));
}
