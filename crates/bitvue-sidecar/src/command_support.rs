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

/// The byte cache of an open stream, `None` when it is not open. Takes the stream's read lock
/// only to clone the `Arc` and releases it before returning, so callers never hold it while
/// reading or decoding the bytes. For callers whose "not open" error is not a wire reply.
pub fn open_byte_cache(core: &Core, stream: StreamId) -> Option<Arc<ByteCache>> {
    let stream_state = core.get_stream(stream);
    let state = stream_state.read();
    let cache = state.byte_cache.as_ref().map(Arc::clone);
    drop(state);
    cache
}

/// The byte cache of an open stream, or the `NotFound "stream not open"` reply. The stream's
/// read lock is released before this returns, so callers never hold it while reading bytes.
pub fn stream_byte_cache(
    core: &Core,
    stream: StreamId,
    request_id: u32,
) -> Result<Arc<ByteCache>, Response> {
    open_byte_cache(core, stream)
        .ok_or_else(|| wire_failure(request_id, WireErrorCode::NotFound, "stream not open"))
}

/// The whole stream's bytes. Infallible: `read_range`'s only failure is a range past the end of
/// the mapping, and `0..len()` never is (#824 -- there is no on-read change detection to fail).
pub fn read_all(cache: &ByteCache) -> &[u8] {
    cache
        .read_range(0, cache.len() as usize)
        .expect("reading a whole mapped file cannot fail")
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

/// The codec `index_stream` found for `stream` (`ContainerModel::codec`: "av1", "avc"), if it ran.
pub fn indexed_codec(
    core: &bitvue_engine::Core,
    stream: bitvue_engine::StreamId,
) -> Option<String> {
    let state = core.get_stream(stream);
    let state = state.read();
    state.container.as_ref().map(|c| c.codec.clone())
}

/// Whether this build decodes pictures of `codec` (an indexed `ContainerModel::codec`): only AV1
/// so far (#1150 tracks the others).
pub fn decoder_available(codec: &str) -> bool {
    codec == "av1"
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
        let _fixture = crate::test_support::open_fixture_bytes(&core, "A", &bytes);
        let cache = stream_byte_cache(&core, StreamId::A, 8).unwrap();
        assert_eq!(read_all(&cache), bytes.as_slice());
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

    // ---- Equivalence classes of `Event`, the frontend's event contract, and lossless fields ----

    /// One event of every variant (with `stream` wherever the variant carries one).
    fn one_of_each(stream: StreamId) -> Vec<Event> {
        use bitvue_engine::event::{Category, ModelKind, Severity};
        vec![
            Event::ModelUpdated {
                kind: ModelKind::Units,
                stream,
            },
            Event::SelectionUpdated {
                stream,
                syntax_node: Some("obu[0]".into()),
                bit_range: Some(bitvue_engine::BitRange {
                    start_bit: 8,
                    end_bit: 16,
                }),
            },
            Event::FrameDecoded {
                stream,
                frame_index: 1,
            },
            Event::WorkerProgress {
                job_id: 1,
                progress: 0.25,
            },
            Event::WorkerFinished { job_id: 1 },
            Event::WorkerError {
                job_id: 1,
                error: "e".into(),
            },
            diagnostic(Severity::Warn, Category::Decode, Some(1)),
            Event::DiagnosticsCleared { stream },
            Event::ExportFinished {
                path: "/o/a.json".into(),
            },
            Event::ExportFailed { error: "e".into() },
        ]
    }

    /// The variant name `Debug` prints first -- an oracle independent of `event_to_json`.
    fn variant_name(event: &Event) -> String {
        format!("{event:?}")
            .split([' ', '{', '('])
            .next()
            .unwrap()
            .to_string()
    }

    fn keys(json: &serde_json::Value) -> Vec<&str> {
        json.as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect()
    }

    /// Equivalence partitioning over the ten `Event` variants: each one is an object tagged with
    /// its own variant name (oracle: `Debug`), the tags are pairwise distinct, and each class has
    /// exactly its own key set -- no field of one variant leaks into another, and no variant drops
    /// `type`.
    #[test]
    fn every_variant_is_tagged_with_its_own_name_and_key_set() {
        let want: [&[&str]; 10] = [
            &["kind", "stream", "type"],
            &["bit_range", "stream", "syntax_node", "type"],
            &["frame_index", "stream", "type"],
            &["job_id", "progress", "type"],
            &["job_id", "type"],
            &["error", "job_id", "type"],
            &["diagnostic", "type"],
            &["stream", "type"],
            &["path", "type"],
            &["error", "type"],
        ];
        let events = one_of_each(StreamId::A);
        assert_eq!(events.len(), want.len());
        let mut tags = std::collections::BTreeSet::new();
        for (event, want) in events.iter().zip(want) {
            let json = event_to_json(event);
            assert_eq!(json["type"], variant_name(event), "{event:?}");
            assert_eq!(keys(&json), want, "{event:?}");
            tags.insert(json["type"].as_str().unwrap().to_string());
        }
        assert_eq!(tags.len(), 10);
    }

    /// Equivalence partitioning over `ModelKind`: every kind is written by its own name, all
    /// distinct, and the stream is written beside it.
    #[test]
    fn model_updated_writes_every_kind_by_name() {
        use bitvue_engine::event::ModelKind;
        let kinds = [
            (ModelKind::Container, "Container"),
            (ModelKind::Units, "Units"),
            (ModelKind::Syntax, "Syntax"),
            (ModelKind::Timeline, "Timeline"),
            (ModelKind::Stats, "Stats"),
            (ModelKind::Metrics, "Metrics"),
        ];
        for (kind, name) in kinds {
            for (stream, s) in [(StreamId::A, "A"), (StreamId::B, "B")] {
                let json = event_to_json(&Event::ModelUpdated { kind, stream });
                assert_eq!(
                    json,
                    serde_json::json!({"type": "ModelUpdated", "kind": name, "stream": s})
                );
            }
        }
    }

    /// The string literals of a one-line TypeScript union alias (`export type X = "a" | "b";`).
    fn ts_union(source: &str, name: &str) -> Vec<String> {
        let line = source
            .lines()
            .find(|line| line.starts_with(&format!("export type {name} = ")))
            .unwrap_or_else(|| panic!("{name} not in the frontend source"));
        line.split_once('=')
            .unwrap()
            .1
            .split('|')
            .map(|t| t.trim().trim_end_matches(';').trim_matches('"').to_string())
            .collect()
    }

    /// Contract with `BridgeEvent` and `StreamId` in `frontend/services/bridge/core.ts`: every
    /// event, from either stream, has a string `type`, and its `stream` -- where the variant has
    /// one -- is one of the frontend's `StreamId` literals (oracle for the value: `StreamId`'s
    /// serde derive). Variants without a stream do not send one.
    #[test]
    fn every_event_meets_the_frontends_bridge_event() {
        let core_ts = include_str!("../../../frontend/services/bridge/core.ts");
        let bridge_event = ts_interface(core_ts, "BridgeEvent");
        let declared: Vec<&str> = bridge_event
            .keys()
            .map(String::as_str)
            .filter(|k| !k.starts_with('['))
            .collect();
        assert_eq!(declared, ["stream", "type"]);
        let stream_ids = ts_union(core_ts, "StreamId");
        assert_eq!(stream_ids, ["A", "B"]);
        for stream in [StreamId::A, StreamId::B] {
            for event in one_of_each(stream) {
                let json = event_to_json(&event);
                assert!(json["type"].is_string(), "{json}");
                let has_stream = !matches!(
                    event,
                    Event::WorkerProgress { .. }
                        | Event::WorkerFinished { .. }
                        | Event::WorkerError { .. }
                        | Event::DiagnosticAdded { .. }
                        | Event::ExportFinished { .. }
                        | Event::ExportFailed { .. }
                );
                assert_eq!(json.get("stream").is_some(), has_stream, "{json}");
                if has_stream {
                    assert_eq!(json["stream"], serde_json::to_value(stream).unwrap());
                    assert!(stream_ids.iter().any(|s| json["stream"] == s.as_str()));
                }
            }
        }
    }

    /// Metamorphic relation: moving an event from stream A to stream B changes its JSON in the
    /// `stream` field only; the stream-less variants do not change at all.
    #[test]
    fn switching_the_stream_changes_only_the_stream_field() {
        for (a, b) in one_of_each(StreamId::A)
            .iter()
            .zip(one_of_each(StreamId::B).iter())
        {
            let (mut a, mut b) = (event_to_json(a), event_to_json(b));
            if let Some(stream) = a.get("stream") {
                assert_eq!((stream, &b["stream"]), (&"A".into(), &"B".into()));
                a.as_object_mut().unwrap().remove("stream");
                b.as_object_mut().unwrap().remove("stream");
            }
            assert_eq!(a, b);
        }
    }

    /// Boundary values of the numeric fields: 0 and each type's maximum come through exactly
    /// (JSON numbers carry a full `u64`/`usize` in serde_json), and the diagnostic's `u8` score
    /// and `u32` count keep their extremes. The timestamp differs from the offset in the first
    /// row so the two fields cannot be swapped unnoticed.
    #[test]
    fn numeric_fields_keep_their_extremes() {
        use bitvue_engine::event::{Category, Diagnostic, Severity};
        for n in [0u64, 1, u64::MAX] {
            let json = event_to_json(&Event::WorkerFinished { job_id: n });
            assert_eq!(json["job_id"].as_u64(), Some(n));
            let json = event_to_json(&Event::WorkerError {
                job_id: n,
                error: String::new(),
            });
            assert_eq!(
                (json["job_id"].as_u64(), &json["error"]),
                (Some(n), &"".into())
            );
        }
        for n in [0usize, usize::MAX] {
            let json = event_to_json(&Event::FrameDecoded {
                stream: StreamId::A,
                frame_index: n,
            });
            assert_eq!(json["frame_index"].as_u64(), Some(n as u64));
        }
        for (id, offset, ts, frame, count, score) in [
            (0, 0, 1, Some(0), 0, 0),
            (
                u64::MAX,
                u64::MAX,
                u64::MAX,
                Some(usize::MAX),
                u32::MAX,
                u8::MAX,
            ),
        ] {
            let json = event_to_json(&Event::DiagnosticAdded {
                diagnostic: Diagnostic {
                    id,
                    severity: Severity::Fatal,
                    stream_id: StreamId::A,
                    message: String::new(),
                    category: Category::Metric,
                    offset_bytes: offset,
                    timestamp_ms: ts,
                    frame_index: frame,
                    count,
                    impact_score: score,
                },
            });
            let d = &json["diagnostic"];
            assert_eq!(d["id"].as_u64(), Some(id));
            assert_eq!(d["offset_bytes"].as_u64(), Some(offset));
            assert_eq!(d["timestamp_ms"].as_u64(), Some(ts));
            assert_eq!(d["frame_index"].as_u64(), frame.map(|f| f as u64));
            assert_eq!(d["count"].as_u64(), Some(u64::from(count)));
            assert_eq!(d["impact_score"].as_u64(), Some(u64::from(score)));
            assert_eq!(d["message"], "");
        }
        // An empty range and a one-bit range at the top of the address space.
        for (start_bit, end_bit) in [(0, 0), (u64::MAX - 1, u64::MAX), (5, 5)] {
            let json = event_to_json(&Event::SelectionUpdated {
                stream: StreamId::B,
                syntax_node: Some(String::new()),
                bit_range: Some(bitvue_engine::BitRange { start_bit, end_bit }),
            });
            assert_eq!(json["bit_range"]["start_bit"].as_u64(), Some(start_bit));
            assert_eq!(json["bit_range"]["end_bit"].as_u64(), Some(end_bit));
            assert_eq!(json["syntax_node"], "");
        }
        // A node without a range and a range without a node are independent of each other.
        let json = event_to_json(&Event::SelectionUpdated {
            stream: StreamId::B,
            syntax_node: Some("n".into()),
            bit_range: None,
        });
        assert_eq!(
            (&json["syntax_node"], &json["bit_range"]),
            (&"n".into(), &serde_json::Value::Null)
        );
        let json = event_to_json(&Event::SelectionUpdated {
            stream: StreamId::B,
            syntax_node: None,
            bit_range: Some(bitvue_engine::BitRange::new(1, 9)),
        });
        assert_eq!(json["syntax_node"], serde_json::Value::Null);
        assert_eq!(
            json["bit_range"],
            serde_json::json!({"start_bit": 1, "end_bit": 9})
        );
    }

    /// Boundary values of `progress`: 0, 1, the smallest positive normal and subnormal, the
    /// largest `f32`, and a negative zero survive the trip through JSON text bit for bit
    /// (read back as `f32`). JSON has no NaN or infinity, so those are written as `null` and the
    /// text still parses.
    #[test]
    fn worker_progress_survives_json_text_at_its_boundaries() {
        let text = |progress: f32| {
            let json = event_to_json(&Event::WorkerProgress {
                job_id: 2,
                progress,
            });
            serde_json::from_slice::<serde_json::Value>(&serde_json::to_vec(&json).unwrap())
                .unwrap()
        };
        for p in [
            0.0f32,
            -0.0,
            1.0,
            0.1,
            f32::MIN_POSITIVE,
            f32::from_bits(1),
            f32::MAX,
            f32::MIN,
        ] {
            let back = text(p);
            assert_eq!(back["job_id"], 2);
            let read = back["progress"].as_f64().unwrap() as f32;
            assert_eq!(read.to_bits(), p.to_bits(), "{p:?} came back as {read:?}");
        }
        for p in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(text(p)["progress"], serde_json::Value::Null, "{p:?}");
        }
    }

    /// Differential against `Path::display`: an export path is written as its display text,
    /// relative, empty and non-ASCII paths included.
    #[test]
    fn export_finished_writes_the_paths_display_text() {
        for path in [
            "",
            "a.json",
            "./out/../a b.json",
            "/결과/보고서.json",
            "C:\\x\\y.json",
        ] {
            let path = std::path::PathBuf::from(path);
            let json = event_to_json(&Event::ExportFinished { path: path.clone() });
            assert_eq!(json["path"], path.display().to_string());
            assert_eq!(json["path"], path.to_str().unwrap());
        }
    }

    /// Error injection: a path that is not UTF-8 (possible on Unix) still yields a JSON string
    /// that serializes and parses back, keeping the parts around the invalid byte.
    #[cfg(unix)]
    #[test]
    fn export_finished_with_a_non_utf8_path_still_writes_valid_json() {
        use std::os::unix::ffi::OsStrExt;
        let path = std::path::PathBuf::from(std::ffi::OsStr::from_bytes(b"/tmp/\xffbad.json"));
        let json = event_to_json(&Event::ExportFinished { path });
        let back: serde_json::Value =
            serde_json::from_slice(&serde_json::to_vec(&json).unwrap()).unwrap();
        let text = back["path"].as_str().unwrap();
        assert!(
            text.starts_with("/tmp/") && text.ends_with("bad.json"),
            "{text}"
        );
    }

    fn arb_stream() -> impl proptest::strategy::Strategy<Value = StreamId> {
        proptest::prop_oneof![
            proptest::strategy::Just(StreamId::A),
            proptest::strategy::Just(StreamId::B)
        ]
    }

    fn arb_event() -> impl proptest::strategy::Strategy<Value = Event> {
        use bitvue_engine::event::{Category, Diagnostic, ModelKind, Severity};
        use proptest::prelude::*;
        let kind = prop_oneof![
            Just(ModelKind::Container),
            Just(ModelKind::Units),
            Just(ModelKind::Syntax),
            Just(ModelKind::Timeline),
            Just(ModelKind::Stats),
            Just(ModelKind::Metrics),
        ];
        let severity = prop_oneof![
            Just(Severity::Info),
            Just(Severity::Warn),
            Just(Severity::Error),
            Just(Severity::Fatal),
        ];
        let category = prop_oneof![
            Just(Category::Container),
            Just(Category::Bitstream),
            Just(Category::Decode),
            Just(Category::Metric),
            Just(Category::IO),
            Just(Category::Worker),
        ];
        let diagnostic = (
            (
                any::<u64>(),
                severity,
                arb_stream(),
                any::<String>(),
                category,
            ),
            (
                any::<u64>(),
                any::<u64>(),
                any::<Option<usize>>(),
                any::<u32>(),
                any::<u8>(),
            ),
        )
            .prop_map(
                |(
                    (id, severity, stream_id, message, category),
                    (offset_bytes, timestamp_ms, frame_index, count, impact_score),
                )| Event::DiagnosticAdded {
                    diagnostic: Diagnostic {
                        id,
                        severity,
                        stream_id,
                        message,
                        category,
                        offset_bytes,
                        timestamp_ms,
                        frame_index,
                        count,
                        impact_score,
                    },
                },
            );
        prop_oneof![
            (kind, arb_stream()).prop_map(|(kind, stream)| Event::ModelUpdated { kind, stream }),
            (
                arb_stream(),
                any::<Option<String>>(),
                any::<Option<(u64, u64)>>()
            )
                .prop_map(|(stream, syntax_node, range)| Event::SelectionUpdated {
                    stream,
                    syntax_node,
                    bit_range: range.map(|(s, e)| bitvue_engine::BitRange::new(s, e)),
                }),
            (arb_stream(), any::<usize>()).prop_map(|(stream, frame_index)| {
                Event::FrameDecoded {
                    stream,
                    frame_index,
                }
            }),
            (
                any::<u64>(),
                proptest::num::f32::NORMAL
                    | proptest::num::f32::SUBNORMAL
                    | proptest::num::f32::ZERO
                    | proptest::num::f32::POSITIVE
                    | proptest::num::f32::NEGATIVE
            )
                .prop_map(|(job_id, progress)| Event::WorkerProgress { job_id, progress }),
            any::<u64>().prop_map(|job_id| Event::WorkerFinished { job_id }),
            (any::<u64>(), any::<String>())
                .prop_map(|(job_id, error)| Event::WorkerError { job_id, error }),
            diagnostic,
            arb_stream().prop_map(|stream| Event::DiagnosticsCleared { stream }),
            any::<String>().prop_map(|p| Event::ExportFinished { path: p.into() }),
            any::<String>().prop_map(|error| Event::ExportFailed { error }),
        ]
    }

    proptest::proptest! {
        /// Property + round trip: for any event (finite progress), the JSON is tagged with the
        /// `Debug` variant name, serializes to text that parses back to the same value (progress:
        /// the same `f32`), and every
        /// field read back equals the event's own field -- strings of any Unicode, integers up to
        /// their type's maximum, and `stream`/`bit_range` equal to their serde derive (the
        /// differential oracle for the two types that have one).
        #[test]
        fn any_event_round_trips_through_json_text(event in arb_event()) {
            let json = event_to_json(&event);
            proptest::prop_assert_eq!(&json["type"], &serde_json::Value::from(variant_name(&event)));
            let back: serde_json::Value =
                serde_json::from_slice(&serde_json::to_vec(&json).unwrap()).unwrap();
            // serde_json's default parser is not correctly rounded for every `f64`, so the
            // progress number is compared below as the `f32` it started as.
            if !matches!(event, Event::WorkerProgress { .. }) {
                proptest::prop_assert_eq!(&back, &json);
            }
            match &event {
                Event::ModelUpdated { kind, stream } => {
                    proptest::prop_assert_eq!(&back["kind"], &serde_json::Value::from(format!("{kind:?}")));
                    proptest::prop_assert_eq!(&back["stream"], &serde_json::to_value(stream).unwrap());
                }
                Event::SelectionUpdated { stream, syntax_node, bit_range } => {
                    proptest::prop_assert_eq!(&back["stream"], &serde_json::to_value(stream).unwrap());
                    proptest::prop_assert_eq!(&back["syntax_node"], &serde_json::to_value(syntax_node).unwrap());
                    proptest::prop_assert_eq!(&back["bit_range"], &serde_json::to_value(bit_range).unwrap());
                }
                Event::FrameDecoded { stream, frame_index } => {
                    proptest::prop_assert_eq!(&back["stream"], &serde_json::to_value(stream).unwrap());
                    proptest::prop_assert_eq!(back["frame_index"].as_u64(), Some(*frame_index as u64));
                }
                Event::WorkerProgress { job_id, progress } => {
                    proptest::prop_assert_eq!(back["job_id"].as_u64(), Some(*job_id));
                    let read = back["progress"].as_f64().unwrap() as f32;
                    proptest::prop_assert_eq!(read.to_bits(), progress.to_bits());
                }
                Event::WorkerFinished { job_id } => {
                    proptest::prop_assert_eq!(back["job_id"].as_u64(), Some(*job_id));
                }
                Event::WorkerError { job_id, error } => {
                    proptest::prop_assert_eq!(back["job_id"].as_u64(), Some(*job_id));
                    proptest::prop_assert_eq!(back["error"].as_str(), Some(error.as_str()));
                }
                Event::DiagnosticAdded { diagnostic: d } => {
                    let j = &back["diagnostic"];
                    proptest::prop_assert_eq!(j["id"].as_u64(), Some(d.id));
                    proptest::prop_assert_eq!(&j["severity"], &serde_json::Value::from(format!("{:?}", d.severity)));
                    proptest::prop_assert_eq!(j["message"].as_str(), Some(d.message.as_str()));
                    proptest::prop_assert_eq!(&j["category"], &serde_json::Value::from(format!("{:?}", d.category)));
                    proptest::prop_assert_eq!(j["offset_bytes"].as_u64(), Some(d.offset_bytes));
                    proptest::prop_assert_eq!(j["timestamp_ms"].as_u64(), Some(d.timestamp_ms));
                    proptest::prop_assert_eq!(j["frame_index"].as_u64(), d.frame_index.map(|f| f as u64));
                    proptest::prop_assert_eq!(j["frame_index"].is_null(), d.frame_index.is_none());
                    proptest::prop_assert_eq!(j["count"].as_u64(), Some(u64::from(d.count)));
                    proptest::prop_assert_eq!(j["impact_score"].as_u64(), Some(u64::from(d.impact_score)));
                }
                Event::DiagnosticsCleared { stream } => {
                    proptest::prop_assert_eq!(&back["stream"], &serde_json::to_value(stream).unwrap());
                }
                Event::ExportFinished { path } => {
                    proptest::prop_assert_eq!(back["path"].as_str(), path.to_str());
                }
                Event::ExportFailed { error } => {
                    proptest::prop_assert_eq!(back["error"].as_str(), Some(error.as_str()));
                }
            }
        }

        /// Property: only the exact texts "A" and "B" are streams; every other string is refused
        /// under the request's id with the text quoted verbatim.
        #[test]
        fn parse_stream_id_refuses_every_other_string(id in proptest::prelude::any::<u32>(), s in "\\PC{0,8}") {
            match parse_stream_id(id, &s) {
                Ok(stream) => proptest::prop_assert_eq!(serde_json::to_value(stream).unwrap(), serde_json::Value::from(s)),
                Err(response) => {
                    proptest::prop_assert!(s != "A" && s != "B");
                    let (rid, code, message) = failure_of(response);
                    proptest::prop_assert_eq!((rid, code), (id, WireErrorCode::InvalidData));
                    proptest::prop_assert_eq!(message, format!("unknown stream id: {s} (expected \"A\" or \"B\")"));
                }
            }
        }

        /// Property: a `String` panic payload of any text comes back unchanged.
        #[test]
        fn panic_payload_message_returns_any_string_payload(text in proptest::prelude::any::<String>()) {
            let owned: Box<dyn std::any::Any + Send> = Box::new(text.clone());
            proptest::prop_assert_eq!(panic_payload_message(owned.as_ref()), text.clone());
            let leaked: &'static str = Box::leak(text.clone().into_boxed_str());
            let borrowed: Box<dyn std::any::Any + Send> = Box::new(leaked);
            proptest::prop_assert_eq!(panic_payload_message(borrowed.as_ref()), text);
        }
    }

    /// Contract with `WireResponse`/`WireError` in `bitvue-desktop/src/protocol.ts`: a failure
    /// built here serializes to keys the desktop reads -- `id`, `ok: false`, `error` with exactly
    /// `code` and `message` (no `offset` key, no `result` key) -- for `&str` and `String`
    /// messages, an empty message and the id boundaries.
    #[test]
    fn wire_failure_json_matches_the_desktops_wire_response() {
        let protocol_ts = include_str!("../../../bitvue-desktop/src/protocol.ts");
        let response_fields = ts_interface(protocol_ts, "WireResponse");
        let error_fields = ts_interface(protocol_ts, "WireError");
        assert_eq!(
            response_fields.keys().collect::<Vec<_>>(),
            ["error", "id", "ok", "result"]
        );
        assert_eq!(
            error_fields.keys().collect::<Vec<_>>(),
            ["code", "message", "offset"]
        );
        for (id, response) in [
            (0, wire_failure(0, WireErrorCode::NotFound, "")),
            (
                u32::MAX,
                wire_failure(u32::MAX, WireErrorCode::Io, String::from("x \"y\"\n")),
            ),
        ] {
            let json = serde_json::to_value(&response).unwrap();
            assert_eq!(keys(&json), ["error", "id", "ok"]);
            assert!(keys(&json).iter().all(|k| response_fields.contains_key(*k)));
            assert_eq!(
                (json["id"].as_u64(), &json["ok"]),
                (Some(u64::from(id)), &false.into())
            );
            assert_eq!(keys(&json["error"]), ["code", "message"]);
            assert!(json["error"]["code"].is_string() && json["error"]["message"].is_string());
            // The frame bytes carry the same object, compact.
            let frames = single_control_frame(response.clone());
            assert_eq!(frames[0].1, serde_json::to_vec(&response).unwrap());
            let parsed: serde_json::Value = serde_json::from_slice(&frames[0].1).unwrap();
            assert_eq!(parsed, json);
        }
        let (_, code, message) = failure_of(wire_failure(
            1,
            WireErrorCode::Io,
            String::from("x \"y\"\n"),
        ));
        assert_eq!((code, message.as_str()), (WireErrorCode::Io, "x \"y\"\n"));
    }

    /// Boundary values for `read_all`: a one-byte file and files just under, at and over a
    /// (tiny) cache segment come back whole and byte for byte; the segment size does not cut the
    /// read short.
    #[test]
    fn read_all_returns_the_whole_file_around_segment_boundaries() {
        use std::io::Write;
        for len in [1usize, 3, 4, 5, 9] {
            let bytes: Vec<u8> = (0..len).map(|i| (i * 37 + 1) as u8).collect();
            let mut file = tempfile::NamedTempFile::new().unwrap();
            file.write_all(&bytes).unwrap();
            let cache = ByteCache::new(file.path(), 4, 8).unwrap();
            assert_eq!(read_all(&cache), bytes.as_slice(), "len {len}");
        }
    }

    /// `open_byte_cache` is `None` for a closed stream and the very cache `stream_byte_cache`
    /// hands out for an open one; it too has released the lock on return.
    #[test]
    fn open_byte_cache_is_the_streams_cache_or_none() {
        let core = Core::new();
        assert!(open_byte_cache(&core, StreamId::A).is_none());
        assert!(open_byte_cache(&core, StreamId::B).is_none());
        let _fixture = crate::test_support::open_fixture_bytes(&core, "B", b"only b");
        assert!(open_byte_cache(&core, StreamId::A).is_none());
        let cache = open_byte_cache(&core, StreamId::B).unwrap();
        assert!(core.get_stream(StreamId::B).try_write().is_some());
        assert!(Arc::ptr_eq(
            &cache,
            &stream_byte_cache(&core, StreamId::B, 1).unwrap()
        ));
        assert_eq!(read_all(&cache), b"only b");
    }

    /// `stream_byte_cache` takes only the stream's read lock (it answers while another reader
    /// holds it) and has released it on return, success or failure: a writer gets in right after,
    /// while the returned cache is still alive.
    #[test]
    fn stream_byte_cache_reads_under_a_shared_lock_and_releases_it() {
        let core = Core::new();
        let state = core.get_stream(StreamId::A);
        {
            let _reader = state.read();
            assert!(stream_byte_cache(&core, StreamId::A, 1).is_err());
        }
        assert!(state.try_write().is_some());
        let _fixture = crate::test_support::open_fixture_bytes(&core, "A", b"bytes");
        let reader = state.read();
        let cache = stream_byte_cache(&core, StreamId::A, 2).unwrap();
        drop(reader);
        assert!(state.try_write().is_some(), "lock still held");
        assert_eq!(read_all(&cache), b"bytes");
    }

    /// State transitions of `stream_byte_cache`: B alone open leaves A not found; closing a
    /// stream makes it not found again, yet a cache handed out before the close keeps reading the
    /// same bytes (it owns them); reopening hands out the new bytes. The request id is echoed at
    /// its maximum.
    #[test]
    fn stream_byte_cache_follows_open_and_close() {
        let core = Core::new();
        let first = crate::test_support::ivf_of_chunks(&[b"first"]);
        let _fixture = crate::test_support::open_fixture_bytes(&core, "B", &first);
        let (id, code, _) = failure_of(
            stream_byte_cache(&core, StreamId::A, u32::MAX)
                .err()
                .unwrap(),
        );
        assert_eq!((id, code), (u32::MAX, WireErrorCode::NotFound));
        let held = stream_byte_cache(&core, StreamId::B, 1).unwrap();

        core.handle_command(bitvue_engine::Command::CloseFile {
            stream: StreamId::B,
        });
        let (_, code, message) =
            failure_of(stream_byte_cache(&core, StreamId::B, 2).err().unwrap());
        assert_eq!(
            (code, message.as_str()),
            (WireErrorCode::NotFound, "stream not open")
        );
        assert_eq!(read_all(&held), first.as_slice());

        let second = crate::test_support::ivf_of_chunks(&[b"second", b"!"]);
        let _fixture = crate::test_support::open_fixture_bytes(&core, "B", &second);
        let cache = stream_byte_cache(&core, StreamId::B, 3).unwrap();
        assert_eq!(read_all(&cache), second.as_slice());
        assert!(!Arc::ptr_eq(&cache, &held));
    }
}
