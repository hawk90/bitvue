//! Small helpers shared across every command module (`commands/*.rs`, `compare.rs`,
//! `debug_yuv.rs`, `decode_bridge.rs`, etc.) -- stream-id parsing, the `BitvueError` ->
//! `WireErrorCode` mapping, panic-payload extraction, and the two response-framing helpers every
//! handler uses. Split out of `main.rs` (2026-08-19) as part of an SRP pass -- `main.rs` had grown
//! to ~4200 lines mixing bootstrap/orchestration with every individual command's implementation
//! and tests; this crate already had the convention (`compare.rs`, `context_menu.rs`,
//! `frame_analysis.rs`, etc. each own their full request-to-response handling) for everything
//! except a handful of commands that had simply never been pulled out yet.

use std::sync::Arc;

use bitvue_engine::{BitvueError, ByteCache, Core, Event, StreamId};
use bitvue_protocol::{FrameKind, Request, Response, WireError, WireErrorCode};
use serde::de::DeserializeOwned;

/// Failure reply with an explicit wire code and message, no byte offset.
pub fn wire_failure(request_id: u32, code: WireErrorCode, message: impl Into<String>) -> Response {
    Response::failure(
        request_id,
        WireError {
            code,
            message: message.into(),
            offset: None,
        },
    )
}

/// Deserializes `request.params` into a handler's params struct; a mismatch is answered with
/// `InvalidData` carrying serde's message verbatim.
pub fn parse_params<T: DeserializeOwned>(request: &Request) -> Result<T, Response> {
    serde_json::from_value(request.params.clone())
        .map_err(|err| wire_failure(request.id, WireErrorCode::InvalidData, err.to_string()))
}

/// The byte cache of an open stream, or the `NotFound "stream not open"` reply. The stream's
/// read lock is released before this returns, so callers never hold it while reading bytes.
pub fn stream_byte_cache(
    core: &Core,
    stream: StreamId,
    request_id: u32,
) -> Result<Arc<ByteCache>, Response> {
    let stream_state = core.get_stream(stream);
    let state = stream_state.read();
    let cache = state.byte_cache.as_ref().map(Arc::clone);
    drop(state);
    cache.ok_or_else(|| wire_failure(request_id, WireErrorCode::NotFound, "stream not open"))
}

/// The whole stream's bytes, or the engine-error reply (`read_range` failure).
pub fn read_all(cache: &ByteCache, request_id: u32) -> Result<&[u8], Response> {
    cache
        .read_range(0, cache.len() as usize)
        .map_err(|err| engine_error_response(request_id, &err))
}

pub fn parse_stream_id(request_id: u32, s: &str) -> Result<StreamId, Response> {
    match s {
        "A" => Ok(StreamId::A),
        "B" => Ok(StreamId::B),
        other => Err(wire_failure(
            request_id,
            WireErrorCode::InvalidData,
            format!("unknown stream id: {other} (expected \"A\" or \"B\")"),
        )),
    }
}

/// Extracts a human-readable message from a `catch_unwind` payload. `panic!("literal")` yields
/// `&'static str`, `panic!("{}", x)`/`.expect(...)`/`.unwrap()` yield `String` -- those two cover
/// the overwhelming majority of real panics; anything else (a custom payload type from
/// `panic_any`) falls back to a generic message rather than failing to report at all.
pub fn panic_payload_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "non-string panic payload".to_string()
    }
}

pub fn single_control_frame(response: Response) -> Vec<(FrameKind, Vec<u8>)> {
    vec![(
        FrameKind::Control,
        serde_json::to_vec(&response).expect("Response always serializes"),
    )]
}

/// Failure reply for an engine error: wire code from [`wire_error_code_for`], message from
/// `Display`, no byte offset.
pub fn engine_error_response(request_id: u32, err: &BitvueError) -> Response {
    wire_failure(request_id, wire_error_code_for(err), err.to_string())
}

/// Mirror of `bitvue_engine::BitvueError` variants onto `WireErrorCode` — see the "not a direct
/// `Serialize` derive" note on `WireErrorCode` in `bitvue-protocol` for why this mapping lives
/// here instead of on the engine's error type.
pub fn wire_error_code_for(err: &BitvueError) -> WireErrorCode {
    match err {
        BitvueError::Io(_) | BitvueError::IoError { .. } => WireErrorCode::Io,
        BitvueError::Parse { .. } => WireErrorCode::Parse,
        BitvueError::InvalidObuType(_) => WireErrorCode::InvalidObuType,
        BitvueError::UnexpectedEof(_) => WireErrorCode::UnexpectedEof,
        BitvueError::UnsupportedCodec(_) => WireErrorCode::UnsupportedCodec,
        BitvueError::Decode(_) => WireErrorCode::Decode,
        BitvueError::InsufficientData { .. } => WireErrorCode::InsufficientData,
        BitvueError::InvalidData(_) => WireErrorCode::InvalidData,
        BitvueError::InvalidFile(_) => WireErrorCode::InvalidFile,
        BitvueError::InvalidRange { .. } => WireErrorCode::InvalidRange,
        BitvueError::FileModified { .. } => WireErrorCode::FileModified,
        BitvueError::FrameNotFound(_) => WireErrorCode::FrameNotFound,
        BitvueError::NotFound(_) => WireErrorCode::NotFound,
        BitvueError::Serialization(_) => WireErrorCode::Serialization,
    }
}

/// Manual `Event` → JSON mapping (`Event` isn't `Serialize` -- it's the internal UI<->Core bus,
/// not a wire contract; see `main.rs`'s module doc).
pub fn event_to_json(event: &Event) -> serde_json::Value {
    match event {
        Event::ModelUpdated { kind, stream } => {
            serde_json::json!({"type": "ModelUpdated", "kind": format!("{kind:?}"), "stream": format!("{stream:?}")})
        }
        Event::SelectionUpdated {
            stream,
            syntax_node,
            bit_range,
        } => {
            serde_json::json!({
                "type": "SelectionUpdated",
                "stream": format!("{stream:?}"),
                "syntax_node": syntax_node,
                "bit_range": bit_range.map(|r| serde_json::json!({
                    "start_bit": r.start_bit,
                    "end_bit": r.end_bit,
                })),
            })
        }
        Event::FrameDecoded {
            stream,
            frame_index,
        } => {
            serde_json::json!({"type": "FrameDecoded", "stream": format!("{stream:?}"), "frame_index": frame_index})
        }
        Event::WorkerProgress { job_id, progress } => {
            serde_json::json!({"type": "WorkerProgress", "job_id": job_id, "progress": progress})
        }
        Event::WorkerFinished { job_id } => {
            serde_json::json!({"type": "WorkerFinished", "job_id": job_id})
        }
        Event::WorkerError { job_id, error } => {
            serde_json::json!({"type": "WorkerError", "job_id": job_id, "error": error})
        }
        Event::DiagnosticAdded { diagnostic } => {
            serde_json::json!({
                "type": "DiagnosticAdded",
                "diagnostic": {
                    "id": diagnostic.id,
                    "severity": format!("{:?}", diagnostic.severity),
                    "message": diagnostic.message,
                    "category": format!("{:?}", diagnostic.category),
                    "offset_bytes": diagnostic.offset_bytes,
                    "timestamp_ms": diagnostic.timestamp_ms,
                    "frame_index": diagnostic.frame_index,
                    "count": diagnostic.count,
                    "impact_score": diagnostic.impact_score,
                },
            })
        }
        Event::DiagnosticsCleared { stream } => {
            serde_json::json!({"type": "DiagnosticsCleared", "stream": format!("{stream:?}")})
        }
        Event::ExportFinished { path } => {
            serde_json::json!({"type": "ExportFinished", "path": path.display().to_string()})
        }
        Event::ExportFailed { error } => {
            serde_json::json!({"type": "ExportFailed", "error": error})
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_error_response_carries_id_code_message_and_no_offset() {
        let err = BitvueError::FrameNotFound(7);
        let resp = engine_error_response(42, &err);
        assert_eq!(resp.id, 42);
        assert!(!resp.ok);
        assert!(resp.result.is_none());
        let wire = resp.error.expect("failure carries an error");
        assert_eq!(wire.code, wire_error_code_for(&err));
        assert!(matches!(wire.code, WireErrorCode::FrameNotFound));
        assert_eq!(wire.message, err.to_string());
        assert_eq!(wire.offset, None);
    }

    fn request(id: u32, params: serde_json::Value) -> Request {
        Request {
            id,
            method: "m".to_string(),
            params,
        }
    }

    fn failure_of(response: Response) -> (u32, WireErrorCode, String) {
        assert!(!response.ok && response.result.is_none(), "{response:?}");
        let error = response.error.unwrap();
        assert_eq!(error.offset, None);
        (response.id, error.code, error.message)
    }

    /// The payload kinds a real panic carries -- `&str` for a literal, `String` for a formatted
    /// message, `expect` or `unwrap` -- read back as their text; any other payload type gets the
    /// fixed fallback instead of being dropped.
    #[test]
    fn panic_payload_message_reads_what_real_panics_carry() {
        let caught = |f: fn()| {
            let payload = std::panic::catch_unwind(f).err().unwrap();
            panic_payload_message(payload.as_ref())
        };
        assert_eq!(caught(|| panic!("a literal")), "a literal");
        assert_eq!(caught(|| panic!("{} of {}", 3, "기준")), "3 of 기준");
        assert_eq!(caught(|| panic!("")), "");
        assert_eq!(
            caught(|| {
                std::hint::black_box(None::<u8>).expect("frame 7 has no tile");
            }),
            "frame 7 has no tile"
        );
        assert_eq!(
            caught(|| {
                std::hint::black_box(None::<u8>).unwrap();
            }),
            "called `Option::unwrap()` on a `None` value"
        );
        assert_eq!(
            caught(|| {
                std::hint::black_box(Err::<u8, _>("bad")).unwrap();
            }),
            "called `Result::unwrap()` on an `Err` value: \"bad\""
        );
        assert_eq!(
            caught(|| std::panic::panic_any(String::from("owned"))),
            "owned"
        );
        for other in [
            caught(|| std::panic::panic_any(7u32)),
            caught(|| std::panic::panic_any(Some("text in an Option"))),
            caught(|| std::panic::panic_any(Box::new("boxed str"))),
        ] {
            assert_eq!(other, "non-string panic payload");
        }
    }

    /// Every engine error variant gets the wire code of the same name (both IO variants share
    /// `IO`), the code serializes to the name the frontend matches on, and the message is the
    /// engine error's own `Display` -- never `CANCELLED` or `INTERNAL`, which only the protocol
    /// layer raises.
    #[test]
    fn engine_errors_map_to_the_wire_code_of_the_same_name() {
        let io = || std::io::Error::new(std::io::ErrorKind::NotFound, "gone");
        let path = std::path::PathBuf::from("/x/clip.ivf");
        let errors: Vec<(BitvueError, &str)> = vec![
            (BitvueError::Io(io()), "IO"),
            (
                BitvueError::IoError {
                    path: path.clone(),
                    source: io(),
                },
                "IO",
            ),
            (
                BitvueError::Parse {
                    offset: 9,
                    message: "m".into(),
                },
                "PARSE",
            ),
            (BitvueError::InvalidObuType(9), "INVALID_OBU_TYPE"),
            (BitvueError::UnexpectedEof(9), "UNEXPECTED_EOF"),
            (
                BitvueError::UnsupportedCodec("x".into()),
                "UNSUPPORTED_CODEC",
            ),
            (BitvueError::Decode("x".into()), "DECODE"),
            (
                BitvueError::InsufficientData {
                    needed: 2,
                    available: 1,
                },
                "INSUFFICIENT_DATA",
            ),
            (BitvueError::InvalidData("x".into()), "INVALID_DATA"),
            (BitvueError::InvalidFile("x".into()), "INVALID_FILE"),
            (
                BitvueError::InvalidRange {
                    offset: 1,
                    length: 2,
                },
                "INVALID_RANGE",
            ),
            (
                BitvueError::FileModified {
                    path,
                    old_size: 1,
                    new_size: 2,
                },
                "FILE_MODIFIED",
            ),
            (BitvueError::FrameNotFound(3), "FRAME_NOT_FOUND"),
            (BitvueError::NotFound("x".into()), "NOT_FOUND"),
            (
                BitvueError::Serialization(serde_json::from_str::<u8>("x").unwrap_err()),
                "SERIALIZATION",
            ),
        ];
        let mut seen = std::collections::BTreeSet::new();
        for (index, (err, name)) in errors.iter().enumerate() {
            let code = wire_error_code_for(err);
            assert_eq!(serde_json::to_value(code).unwrap(), *name, "{err:?}");
            seen.insert(*name);
            let (id, wire_code, message) = failure_of(engine_error_response(index as u32, err));
            assert_eq!((id, wire_code), (index as u32, code));
            assert_eq!(message, err.to_string());
        }
        // 15 variants, 14 codes: only the two IO variants share one.
        assert_eq!(seen.len(), 14);
        assert!(!seen.contains("CANCELLED") && !seen.contains("INTERNAL"));
    }

    /// Exactly "A" and "B" name a stream; anything else -- other case, padding, empty, longer --
    /// is refused with the text it was given.
    #[test]
    fn parse_stream_id_takes_only_a_and_b() {
        assert!(matches!(parse_stream_id(1, "A"), Ok(StreamId::A)));
        assert!(matches!(parse_stream_id(1, "B"), Ok(StreamId::B)));
        for bad in ["a", "b", "C", "", " A", "A ", "AB", "Ａ"] {
            let (id, code, message) = failure_of(parse_stream_id(5, bad).err().unwrap());
            assert_eq!((id, code), (5, WireErrorCode::InvalidData));
            assert_eq!(
                message,
                format!("unknown stream id: {bad} (expected \"A\" or \"B\")")
            );
        }
    }

    /// Params that fit come back as the struct; ones that do not are answered with `INVALID_DATA`
    /// and serde's own message, under the request's id. `{}` fits a struct whose fields all have
    /// defaults, but absent params (null) do not fit any struct: the desktop client always sends
    /// `{}` (`sidecarClient.ts` `request(method, params = {})`), so every method works without
    /// params from there.
    #[test]
    fn parse_params_answers_a_mismatch_with_serdes_message() {
        #[derive(serde::Deserialize, Debug)]
        struct P {
            n: u8,
        }
        #[derive(serde::Deserialize, Debug, Default)]
        #[serde(default)]
        struct Opt {
            n: u8,
        }
        let ok: P = parse_params(&request(1, serde_json::json!({"n": 255}))).unwrap();
        assert_eq!(ok.n, 255);
        let opt: Opt = parse_params(&request(1, serde_json::json!({}))).unwrap();
        assert_eq!(opt.n, 0);
        assert!(parse_params::<Opt>(&request(1, serde_json::Value::Null)).is_err());
        // serde also takes a struct as a positional array; that is its default, not ours.
        let positional: P = parse_params(&request(1, serde_json::json!([7]))).unwrap();
        assert_eq!(positional.n, 7);
        for params in [
            serde_json::json!({}),
            serde_json::json!({"n": 256}),
            serde_json::json!({"n": -1}),
            serde_json::json!({"n": true}),
            serde_json::json!({"n": 1.5}),
            serde_json::json!([]),
            serde_json::json!([1, 2]),
            serde_json::Value::Null,
        ] {
            let want = serde_json::from_value::<P>(params.clone())
                .unwrap_err()
                .to_string();
            let (id, code, message) =
                failure_of(parse_params::<P>(&request(77, params)).err().unwrap());
            assert_eq!((id, code), (77, WireErrorCode::InvalidData));
            assert_eq!(message, want);
        }
    }

    /// One control frame whose bytes parse back to the same response, for both outcomes.
    #[test]
    fn single_control_frame_is_the_response_as_json() {
        for response in [
            Response::success(3, serde_json::json!({"a": [1, 2]})),
            wire_failure(4, WireErrorCode::NotFound, "nope"),
        ] {
            let frames = single_control_frame(response.clone());
            assert_eq!(frames.len(), 1);
            assert!(matches!(frames[0].0, FrameKind::Control));
            let back: serde_json::Value = serde_json::from_slice(&frames[0].1).unwrap();
            assert_eq!(back, serde_json::to_value(&response).unwrap());
        }
    }

    /// A stream that is not open is `NOT_FOUND`; an open one hands back its own bytes, whole,
    /// and opening A does not open B.
    #[test]
    fn stream_byte_cache_is_the_open_streams_bytes() {
        let core = Core::new();
        let (id, code, message) =
            failure_of(stream_byte_cache(&core, StreamId::A, 8).err().unwrap());
        assert_eq!(
            (id, code, message.as_str()),
            (8, WireErrorCode::NotFound, "stream not open")
        );

        let bytes = crate::test_support::ivf_of_chunks(&[b"abc", b"de"]);
        crate::test_support::open_fixture_bytes(&core, "A", &bytes);
        let cache = stream_byte_cache(&core, StreamId::A, 8).unwrap();
        assert_eq!(read_all(&cache, 8).unwrap(), bytes.as_slice());
        assert!(stream_byte_cache(&core, StreamId::B, 8).is_err());
    }

    /// Every event variant's JSON, field by field.
    #[test]
    fn event_to_json_writes_every_variant() {
        use bitvue_engine::event::ModelKind;
        let cases = [
            (
                Event::ModelUpdated {
                    kind: ModelKind::Syntax,
                    stream: StreamId::B,
                },
                serde_json::json!({"type": "ModelUpdated", "kind": "Syntax", "stream": "B"}),
            ),
            (
                Event::SelectionUpdated {
                    stream: StreamId::A,
                    syntax_node: None,
                    bit_range: None,
                },
                serde_json::json!({"type": "SelectionUpdated", "stream": "A", "syntax_node": null, "bit_range": null}),
            ),
            (
                Event::SelectionUpdated {
                    stream: StreamId::A,
                    syntax_node: Some("obu[2].tile".into()),
                    bit_range: Some(bitvue_engine::BitRange {
                        start_bit: 0,
                        end_bit: u64::MAX,
                    }),
                },
                serde_json::json!({"type": "SelectionUpdated", "stream": "A", "syntax_node": "obu[2].tile",
                    "bit_range": {"start_bit": 0, "end_bit": u64::MAX}}),
            ),
            (
                Event::FrameDecoded {
                    stream: StreamId::B,
                    frame_index: 12,
                },
                serde_json::json!({"type": "FrameDecoded", "stream": "B", "frame_index": 12}),
            ),
            (
                Event::WorkerProgress {
                    job_id: 4,
                    progress: 0.5,
                },
                serde_json::json!({"type": "WorkerProgress", "job_id": 4, "progress": 0.5}),
            ),
            (
                Event::WorkerFinished { job_id: 4 },
                serde_json::json!({"type": "WorkerFinished", "job_id": 4}),
            ),
            (
                Event::WorkerError {
                    job_id: 4,
                    error: "e".into(),
                },
                serde_json::json!({"type": "WorkerError", "job_id": 4, "error": "e"}),
            ),
            (
                Event::DiagnosticsCleared {
                    stream: StreamId::A,
                },
                serde_json::json!({"type": "DiagnosticsCleared", "stream": "A"}),
            ),
            (
                Event::ExportFinished {
                    path: "/tmp/out dir/a.json".into(),
                },
                serde_json::json!({"type": "ExportFinished", "path": "/tmp/out dir/a.json"}),
            ),
            (
                Event::ExportFailed { error: "e".into() },
                serde_json::json!({"type": "ExportFailed", "error": "e"}),
            ),
        ];
        for (event, want) in cases {
            assert_eq!(event_to_json(&event), want, "{event:?}");
        }
    }

    fn diagnostic(
        severity: bitvue_engine::event::Severity,
        category: bitvue_engine::event::Category,
        frame_index: Option<usize>,
    ) -> Event {
        Event::DiagnosticAdded {
            diagnostic: bitvue_engine::event::Diagnostic {
                id: 9,
                severity,
                stream_id: StreamId::B,
                message: "cannot open".into(),
                category,
                offset_bytes: 1 << 40,
                timestamp_ms: 5,
                frame_index,
                count: 2,
                impact_score: 100,
            },
        }
    }

    /// The fields of a quoted TypeScript interface, and the string literals of each union-typed
    /// field, read from the frontend source the sidecar's JSON has to match.
    fn ts_interface(source: &str, name: &str) -> std::collections::BTreeMap<String, Vec<String>> {
        let start = source
            .find(&format!("export interface {name} "))
            .unwrap_or_else(|| panic!("{name} not in the frontend source"));
        let body = &source[start..];
        let body = &body[body.find('{').unwrap() + 1..body.find("\n}").unwrap()];
        body.lines()
            .filter_map(|line| line.trim().split_once(':'))
            .map(|(field, ty)| {
                let literals = ty
                    .split('|')
                    .filter_map(|t| t.trim().trim_end_matches(';').strip_prefix('"'))
                    .map(|t| t.trim_end_matches('"').to_string())
                    .collect();
                (field.trim_end_matches('?').to_string(), literals)
            })
            .collect()
    }

    /// Contract with `BridgeDiagnostic` in `frontend/services/bridge/stream.ts`: the diagnostic
    /// object has exactly the interface's fields, and every engine severity and category is one
    /// of the interface's literals. A field renamed on one side only fails here.
    #[test]
    fn diagnostic_json_matches_the_frontends_bridge_diagnostic() {
        use bitvue_engine::event::{Category, Severity};
        let frontend = ts_interface(
            include_str!("../../../frontend/services/bridge/stream.ts"),
            "BridgeDiagnostic",
        );
        let json = event_to_json(&diagnostic(Severity::Error, Category::IO, Some(3)));
        assert_eq!(json["type"], "DiagnosticAdded");
        let object = json["diagnostic"].as_object().unwrap();
        let keys: Vec<&String> = object.keys().collect();
        let fields: Vec<&String> = frontend.keys().collect();
        assert_eq!(keys, fields);
        assert_eq!(object["message"], "cannot open");
        assert_eq!(object["offset_bytes"], 1u64 << 40);
        assert_eq!(object["frame_index"], 3);
        assert_eq!(object["impact_score"], 100);
        let none = event_to_json(&diagnostic(Severity::Info, Category::Worker, None));
        assert_eq!(none["diagnostic"]["frame_index"], serde_json::Value::Null);

        let severities = [
            Severity::Info,
            Severity::Warn,
            Severity::Error,
            Severity::Fatal,
        ];
        let categories = [
            Category::Container,
            Category::Bitstream,
            Category::Decode,
            Category::Metric,
            Category::IO,
            Category::Worker,
        ];
        let written = |field: &str, json: serde_json::Value| -> String {
            json["diagnostic"][field].as_str().unwrap().to_string()
        };
        let mut seen = Vec::new();
        for severity in severities {
            seen.push(written(
                "severity",
                event_to_json(&diagnostic(severity, Category::IO, None)),
            ));
        }
        assert_eq!(seen, frontend["severity"]);
        let mut seen = Vec::new();
        for category in categories {
            seen.push(written(
                "category",
                event_to_json(&diagnostic(Severity::Info, category, None)),
            ));
        }
        assert_eq!(seen, frontend["category"]);
    }

    /// Contract with `SelectionUpdatedEvent` in `frontend/services/bridge/syntaxHex.ts`.
    #[test]
    fn selection_json_matches_the_frontends_selection_event() {
        let frontend = ts_interface(
            include_str!("../../../frontend/services/bridge/syntaxHex.ts"),
            "SelectionUpdatedEvent",
        );
        let json = event_to_json(&Event::SelectionUpdated {
            stream: StreamId::A,
            syntax_node: Some("n".into()),
            bit_range: Some(bitvue_engine::BitRange {
                start_bit: 1,
                end_bit: 2,
            }),
        });
        for field in frontend.keys() {
            assert!(json.get(field).is_some(), "{field} missing from {json}");
        }
        let range = json["bit_range"].as_object().unwrap();
        assert_eq!(range.keys().collect::<Vec<_>>(), ["end_bit", "start_bit"]);
    }
}
