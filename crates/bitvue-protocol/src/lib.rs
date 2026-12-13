//! Wire protocol between `bitvue-desktop` (Electron main process) and the `bitvue-engine`
//! sidecar process. Spec: `docs/DEVELOPMENT_PHASES.md` § "bitvue-protocol wire schema v0".
//!
//! Transport is a single stdio duplex channel. `stdout`/`stdin` carry only framed protocol
//! bytes; `stderr` is reserved for logs/panic output so a sidecar crash stays diagnosable.
//! This crate intentionally does not depend on `bitvue-engine` — the wire contract must stay
//! stable independent of internal engine error/type changes. Mapping engine errors onto
//! [`WireErrorCode`] is the sidecar binary's job, not this crate's.

use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};

/// Frame header size in bytes: 1 (kind) + 4 (correlation_id, little-endian) + 4 (payload_len, little-endian).
pub const FRAME_HEADER_LEN: usize = 9;

/// Current protocol version, exchanged during the `hello` handshake.
pub const PROTOCOL_VERSION: &str = "0.1.0";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FrameKind {
    /// Small structured JSON (`Request`/`Response`).
    Control = 0,
    /// Raw bytes — decoded frame planes, QP/MV typed arrays, hex ranges, etc. No wrapper encoding.
    Data = 1,
    /// Sidecar-initiated push (progress, warnings). `correlation_id` is 0 unless tied to a subscription.
    Event = 2,
}

impl FrameKind {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Control),
            1 => Some(Self::Data),
            2 => Some(Self::Event),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FrameHeader {
    pub kind: FrameKind,
    pub correlation_id: u32,
    pub payload_len: u32,
}

impl FrameHeader {
    pub fn encode(&self) -> [u8; FRAME_HEADER_LEN] {
        let mut buf = [0u8; FRAME_HEADER_LEN];
        buf[0] = self.kind as u8;
        buf[1..5].copy_from_slice(&self.correlation_id.to_le_bytes());
        buf[5..9].copy_from_slice(&self.payload_len.to_le_bytes());
        buf
    }

    pub fn decode(buf: &[u8; FRAME_HEADER_LEN]) -> Result<Self, ProtocolError> {
        let kind = FrameKind::from_u8(buf[0]).ok_or(ProtocolError::UnknownFrameKind(buf[0]))?;
        let correlation_id = u32::from_le_bytes(buf[1..5].try_into().unwrap());
        let payload_len = u32::from_le_bytes(buf[5..9].try_into().unwrap());
        Ok(Self {
            kind,
            correlation_id,
            payload_len,
        })
    }
}

/// What [`read_incoming_frame`] found on the wire.
#[derive(Debug)]
pub enum Incoming {
    /// A frame of a kind this protocol version knows.
    Frame(FrameHeader, Vec<u8>),
    /// A frame whose kind byte is not one of [`FrameKind`] -- e.g. from a peer on a newer
    /// protocol. The declared payload has been read and dropped, so the stream is still in step
    /// and the next frame can be read; `correlation_id` lets the caller answer it.
    UnknownKind {
        kind: u8,
        correlation_id: u32,
        payload_len: u32,
    },
}

/// Read one frame, tolerating an unknown kind byte (see [`Incoming::UnknownKind`]).
/// `Ok(None)` is a clean end of stream (no byte of a next header arrived).
///
/// The payload buffer grows with the bytes that actually arrive, never with the length the
/// header claims: a 9-byte header may declare 4 GiB, and the peer is not obliged to send it. An
/// unknown frame's payload is not kept at all -- it is only counted while it is drained.
pub fn read_incoming_frame<R: Read>(reader: &mut R) -> io::Result<Option<Incoming>> {
    let mut header_buf = [0u8; FRAME_HEADER_LEN];
    match reader.read_exact(&mut header_buf) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(err) => return Err(err),
    }
    let payload_len = u32::from_le_bytes(header_buf[5..9].try_into().unwrap());
    let header = match FrameHeader::decode(&header_buf) {
        Ok(header) => header,
        Err(ProtocolError::UnknownFrameKind(kind)) => {
            let drained = io::copy(
                &mut reader.by_ref().take(u64::from(payload_len)),
                &mut io::sink(),
            )?;
            if drained != u64::from(payload_len) {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            return Ok(Some(Incoming::UnknownKind {
                kind,
                correlation_id: u32::from_le_bytes(header_buf[1..5].try_into().unwrap()),
                payload_len,
            }));
        }
    };
    let mut payload = Vec::new();
    reader
        .by_ref()
        .take(u64::from(header.payload_len))
        .read_to_end(&mut payload)?;
    if payload.len() != header.payload_len as usize {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(Some(Incoming::Frame(header, payload)))
}

/// Read one frame. `Ok(None)` is a clean end of stream (no byte of a next header arrived); an
/// unknown kind byte is an `InvalidData` error. A reader that must survive a peer's unknown
/// frame uses [`read_incoming_frame`] instead.
pub fn read_frame<R: Read>(reader: &mut R) -> io::Result<Option<(FrameHeader, Vec<u8>)>> {
    match read_incoming_frame(reader)? {
        None => Ok(None),
        Some(Incoming::Frame(header, payload)) => Ok(Some((header, payload))),
        Some(Incoming::UnknownKind { kind, .. }) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            ProtocolError::UnknownFrameKind(kind).to_string(),
        )),
    }
}

/// Write one frame (header, payload, flush).
pub fn write_frame<W: Write>(
    writer: &mut W,
    kind: FrameKind,
    correlation_id: u32,
    payload: &[u8],
) -> io::Result<()> {
    let payload_len = u32::try_from(payload.len()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "payload does not fit the u32 length field",
        )
    })?;
    let header = FrameHeader {
        kind,
        correlation_id,
        payload_len,
    };
    writer.write_all(&header.encode())?;
    writer.write_all(payload)?;
    writer.flush()
}

#[derive(Debug, thiserror::Error)]
pub enum ProtocolError {
    #[error("unknown frame kind byte: {0}")]
    UnknownFrameKind(u8),
}

/// Control-plane request (main -> sidecar).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub id: u32,
    pub method: String,
    #[serde(default)]
    pub params: serde_json::Value,
}

/// Control-plane response (sidecar -> main). `result` carries small structured data, or
/// metadata for a `Data` frame that immediately follows with the same `correlation_id`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Response {
    pub id: u32,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<WireError>,
}

impl Response {
    pub fn success(id: u32, result: serde_json::Value) -> Self {
        Self {
            id,
            ok: true,
            result: Some(result),
            error: None,
        }
    }

    pub fn failure(id: u32, error: WireError) -> Self {
        Self {
            id,
            ok: false,
            result: None,
            error: Some(error),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireError {
    pub code: WireErrorCode,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
}

/// Stable wire-level error taxonomy. Deliberately a curated mirror of
/// `bitvue_engine::error::BitvueError`'s variants, not a direct `Serialize` derive on that type —
/// keeps the cross-process contract stable if internal engine error fields change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum WireErrorCode {
    Io,
    Parse,
    InvalidObuType,
    UnexpectedEof,
    UnsupportedCodec,
    Decode,
    InsufficientData,
    InvalidData,
    InvalidFile,
    InvalidRange,
    FileModified,
    FrameNotFound,
    NotFound,
    Serialization,
    /// Raised by the protocol layer itself in response to `cancel_request` — not a `BitvueError` variant.
    Cancelled,
    /// Fallback for engine errors that don't map cleanly to a known code.
    Internal,
}

/// Params for the `cancel_request` control method.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CancelParams {
    pub target_id: u32,
}

/// Params for the `hello` handshake (main -> sidecar, first message on startup).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelloParams {
    pub client_version: String,
}

/// Result of the `hello` handshake (sidecar -> main).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelloResult {
    pub protocol_version: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_header_roundtrip() {
        let header = FrameHeader {
            kind: FrameKind::Data,
            correlation_id: 42,
            payload_len: 12_582_912,
        };
        let encoded = header.encode();
        let decoded = FrameHeader::decode(&encoded).unwrap();
        assert_eq!(decoded.kind, FrameKind::Data);
        assert_eq!(decoded.correlation_id, 42);
        assert_eq!(decoded.payload_len, 12_582_912);
    }

    #[test]
    fn unknown_frame_kind_rejected() {
        let mut buf = [0u8; FRAME_HEADER_LEN];
        buf[0] = 255;
        assert!(matches!(
            FrameHeader::decode(&buf),
            Err(ProtocolError::UnknownFrameKind(255))
        ));
    }

    fn frame_bytes(kind: u8, id: u32, declared_len: u32, body: &[u8]) -> Vec<u8> {
        let mut v = vec![kind];
        v.extend_from_slice(&id.to_le_bytes());
        v.extend_from_slice(&declared_len.to_le_bytes());
        v.extend_from_slice(body);
        v
    }

    #[test]
    fn a_header_declaring_4_gib_does_not_allocate_4_gib() {
        // Nine bytes, no body: the test allocator aborts above 1 GiB live heap.
        let mut input = io::Cursor::new(frame_bytes(0, 7, u32::MAX, b""));
        let err = read_frame(&mut input).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn a_short_body_is_an_error_not_a_frame() {
        let mut input = io::Cursor::new(frame_bytes(0, 7, 10, b"abc"));
        let err = read_frame(&mut input).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
    }

    /// Current behaviour, pinned: a header cut after 1..8 bytes also reads as a clean end, though
    /// the doc says a clean end is "no byte of a next header arrived" (#1047).
    #[test]
    fn a_partial_header_is_a_clean_end_of_stream() {
        for n in 0..FRAME_HEADER_LEN {
            let mut input = io::Cursor::new(vec![0u8; n]);
            assert!(read_frame(&mut input).unwrap().is_none(), "{n} bytes");
        }
    }

    #[test]
    fn an_unknown_kind_is_invalid_data() {
        let mut input = io::Cursor::new(frame_bytes(9, 1, 0, b""));
        let err = read_frame(&mut input).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn an_unknown_kind_is_drained_so_the_next_frame_still_reads() {
        let mut wire = frame_bytes(9, 7, 3, b"abc");
        write_frame(&mut wire, FrameKind::Control, 8, b"{}").unwrap();
        let mut input = io::Cursor::new(wire);
        match read_incoming_frame(&mut input).unwrap().unwrap() {
            Incoming::UnknownKind {
                kind,
                correlation_id,
                payload_len,
            } => assert_eq!((kind, correlation_id, payload_len), (9, 7, 3)),
            other => panic!("{other:?}"),
        }
        match read_incoming_frame(&mut input).unwrap().unwrap() {
            Incoming::Frame(h, p) => {
                assert_eq!(
                    (h.kind, h.correlation_id, p.as_slice()),
                    (FrameKind::Control, 8, &b"{}"[..])
                )
            }
            other => panic!("{other:?}"),
        }
        assert!(read_incoming_frame(&mut input).unwrap().is_none());
    }

    #[test]
    fn an_unknown_kind_with_a_short_body_is_an_error_and_never_allocates_the_declared_size() {
        let mut input = io::Cursor::new(frame_bytes(9, 7, u32::MAX, b"abc"));
        let err = read_incoming_frame(&mut input).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn frames_follow_each_other_and_round_trip() {
        let mut wire = Vec::new();
        write_frame(&mut wire, FrameKind::Control, 1, b"{}").unwrap();
        write_frame(&mut wire, FrameKind::Data, 2, b"").unwrap();
        write_frame(&mut wire, FrameKind::Event, 0, &[0xff; 70_000]).unwrap();
        let mut input = io::Cursor::new(wire);
        let (h, p) = read_frame(&mut input).unwrap().unwrap();
        assert_eq!(
            (h.kind, h.correlation_id, p.as_slice()),
            (FrameKind::Control, 1, &b"{}"[..])
        );
        let (h, p) = read_frame(&mut input).unwrap().unwrap();
        assert_eq!((h.kind, h.correlation_id, p.len()), (FrameKind::Data, 2, 0));
        let (h, p) = read_frame(&mut input).unwrap().unwrap();
        assert_eq!(
            (h.kind, h.correlation_id, p.len()),
            (FrameKind::Event, 0, 70_000)
        );
        assert!(read_frame(&mut input).unwrap().is_none());
    }

    #[test]
    fn response_envelope_serializes_as_documented() {
        let ok = Response::success(1, serde_json::json!({"frame_index": 183}));
        let json = serde_json::to_value(&ok).unwrap();
        assert_eq!(json["ok"], true);
        assert_eq!(json["result"]["frame_index"], 183);
        assert!(json.get("error").is_none());

        let err = Response::failure(
            2,
            WireError {
                code: WireErrorCode::Parse,
                message: "bad OBU".into(),
                offset: Some(4096),
            },
        );
        let json = serde_json::to_value(&err).unwrap();
        assert_eq!(json["ok"], false);
        assert_eq!(json["error"]["code"], "PARSE");
        assert!(json.get("result").is_none());
    }

    /// The header bytes are the spec's layout (`docs/DEVELOPMENT_PHASES.md` wire schema v0, and
    /// `bitvue-desktop/src/protocol.ts`): kind, then correlation_id and payload_len little-endian.
    /// A round trip alone would also pass a big-endian or swapped-field encoder.
    #[test]
    fn frame_header_bytes_are_kind_then_little_endian_id_and_length() {
        let header = FrameHeader {
            kind: FrameKind::Event,
            correlation_id: 0x0102_0304,
            payload_len: 0x0A0B_0C0D,
        };
        assert_eq!(
            header.encode(),
            [2, 0x04, 0x03, 0x02, 0x01, 0x0D, 0x0C, 0x0B, 0x0A]
        );
    }

    #[test]
    fn frame_kind_bytes_are_the_wire_values() {
        for (byte, kind) in [
            (0, FrameKind::Control),
            (1, FrameKind::Data),
            (2, FrameKind::Event),
        ] {
            assert_eq!(FrameKind::from_u8(byte), Some(kind));
            assert_eq!(kind as u8, byte);
        }
        assert_eq!(FrameKind::from_u8(3), None);
        assert_eq!(FrameKind::from_u8(u8::MAX), None);
    }

    /// A reader error that is not an end of stream is passed on, not taken for a clean end.
    #[test]
    fn a_reader_error_while_reading_the_header_is_returned() {
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
        }
        let err = read_frame(&mut Broken).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
        let err = read_incoming_frame(&mut Broken).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
    }

    /// A reader error in the middle of a body (known or unknown kind) is passed on as it is.
    #[test]
    fn a_reader_error_while_reading_the_body_is_returned() {
        struct FailAfter(Vec<u8>);
        impl Read for FailAfter {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.0.is_empty() {
                    return Err(io::ErrorKind::ConnectionReset.into());
                }
                let n = buf.len().min(self.0.len());
                buf[..n].copy_from_slice(&self.0[..n]);
                self.0.drain(..n);
                Ok(n)
            }
        }
        for kind in [0u8, 9] {
            let mut input = FailAfter(frame_bytes(kind, 1, 4, b"ab"));
            let err = read_incoming_frame(&mut input).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::ConnectionReset, "kind {kind}");
        }
    }

    /// The writer's errors (header or body) are passed on; nothing is flushed after a failure.
    #[test]
    fn a_writer_error_is_returned() {
        struct Limited(usize, Vec<u8>);
        impl Write for Limited {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                if self.1.len() >= self.0 {
                    return Err(io::ErrorKind::WriteZero.into());
                }
                let n = buf.len().min(self.0 - self.1.len());
                self.1.extend_from_slice(&buf[..n]);
                Ok(n)
            }
            fn flush(&mut self) -> io::Result<()> {
                Err(io::ErrorKind::Other.into())
            }
        }
        for limit in [0, 4, FRAME_HEADER_LEN, FRAME_HEADER_LEN + 1] {
            let mut out = Limited(limit, Vec::new());
            let err = write_frame(&mut out, FrameKind::Data, 1, b"xy").unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::WriteZero, "limit {limit}");
        }
        // Everything written: the flush error is the one returned.
        let mut out = Limited(100, Vec::new());
        let err = write_frame(&mut out, FrameKind::Data, 1, b"xy").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Other);
        assert_eq!(out.1.len(), FRAME_HEADER_LEN + 2);
    }

    /// The largest correlation id and an unknown kind's largest declared length survive intact;
    /// a zero-length unknown frame is drained without reading anything past its header.
    #[test]
    fn boundary_ids_and_lengths_are_read_back() {
        let mut wire = Vec::new();
        write_frame(&mut wire, FrameKind::Control, u32::MAX, b"").unwrap();
        wire.extend(frame_bytes(3, u32::MAX, 0, b""));
        let mut input = io::Cursor::new(wire);
        let (h, p) = read_frame(&mut input).unwrap().unwrap();
        assert_eq!(
            (h.kind, h.correlation_id, h.payload_len),
            (FrameKind::Control, u32::MAX, 0)
        );
        assert!(p.is_empty());
        match read_incoming_frame(&mut input).unwrap().unwrap() {
            Incoming::UnknownKind {
                kind,
                correlation_id,
                payload_len,
            } => assert_eq!((kind, correlation_id, payload_len), (3, u32::MAX, 0)),
            other => panic!("{other:?}"),
        }
        assert!(read_incoming_frame(&mut input).unwrap().is_none());
    }

    /// Bytes after a frame's declared payload are the next frame, never part of this one.
    #[test]
    fn a_frame_reads_exactly_its_declared_length() {
        let mut input = io::Cursor::new(frame_bytes(1, 5, 2, b"abcdef"));
        let (_, p) = read_frame(&mut input).unwrap().unwrap();
        assert_eq!(p, b"ab");
        assert_eq!(input.position(), (FRAME_HEADER_LEN + 2) as u64);
    }

    /// The wire error codes are the strings the desktop side shows (`request failed
    /// [INVALID_RANGE]: ...`): SCREAMING_SNAKE_CASE of each variant, and nothing else deserializes.
    #[test]
    fn every_wire_error_code_has_its_documented_string() {
        use WireErrorCode::*;
        let codes = [
            (Io, "IO"),
            (Parse, "PARSE"),
            (InvalidObuType, "INVALID_OBU_TYPE"),
            (UnexpectedEof, "UNEXPECTED_EOF"),
            (UnsupportedCodec, "UNSUPPORTED_CODEC"),
            (Decode, "DECODE"),
            (InsufficientData, "INSUFFICIENT_DATA"),
            (InvalidData, "INVALID_DATA"),
            (InvalidFile, "INVALID_FILE"),
            (InvalidRange, "INVALID_RANGE"),
            (FileModified, "FILE_MODIFIED"),
            (FrameNotFound, "FRAME_NOT_FOUND"),
            (NotFound, "NOT_FOUND"),
            (Serialization, "SERIALIZATION"),
            (Cancelled, "CANCELLED"),
            (Internal, "INTERNAL"),
        ];
        for (code, text) in codes {
            assert_eq!(serde_json::to_value(code).unwrap(), text);
            let back: WireErrorCode = serde_json::from_value(text.into()).unwrap();
            assert_eq!(back, code);
        }
        for bad in ["io", "Io", "TIMEOUT", ""] {
            assert!(
                serde_json::from_value::<WireErrorCode>(bad.into()).is_err(),
                "{bad}"
            );
        }
    }

    /// Malformed control payloads are errors, not defaulted requests; a missing `params` is
    /// `null` (`#[serde(default)]`), unknown fields are ignored.
    #[test]
    fn request_json_edges() {
        for bad in [
            &b""[..],
            b"{",
            b"null",
            b"[]",
            b"{\"id\":1}",
            b"{\"method\":\"hello\"}",
            b"{\"id\":-1,\"method\":\"hello\"}",
            b"{\"id\":4294967296,\"method\":\"hello\"}",
            b"{\"id\":\"1\",\"method\":\"hello\"}",
            b"\xff\xfe",
        ] {
            assert!(
                serde_json::from_slice::<Request>(bad).is_err(),
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
        let r: Request =
            serde_json::from_slice(b"{\"id\":4294967295,\"method\":\"m\",\"extra\":1}").unwrap();
        assert_eq!((r.id, r.method.as_str()), (u32::MAX, "m"));
        assert!(r.params.is_null());
    }

    /// A response read back from the wire: absent `result`/`error` are `None`, an error's
    /// `offset` is optional and skipped when absent.
    #[test]
    fn response_json_edges() {
        let r: Response = serde_json::from_str(r#"{"id":3,"ok":true}"#).unwrap();
        assert!(r.ok && r.result.is_none() && r.error.is_none());
        let r: Response = serde_json::from_str(
            r#"{"id":3,"ok":false,"error":{"code":"CANCELLED","message":"m"}}"#,
        )
        .unwrap();
        let e = r.error.unwrap();
        assert_eq!((e.code, e.offset), (WireErrorCode::Cancelled, None));
        let json = serde_json::to_value(WireError {
            code: WireErrorCode::Io,
            message: String::new(),
            offset: None,
        })
        .unwrap();
        assert!(json.get("offset").is_none(), "{json}");
        assert!(serde_json::from_str::<Response>(r#"{"id":3}"#).is_err());
        assert!(serde_json::from_str::<CancelParams>(r#"{"target_id":-1}"#).is_err());
        let hello: HelloResult = serde_json::from_str(r#"{"protocol_version":"0.1.0"}"#).unwrap();
        assert!(hello.capabilities.is_empty());
        assert!(serde_json::from_str::<HelloParams>("{}").is_err());
    }

    mod prop {
        use super::super::*;
        use proptest::prelude::*;

        fn kind() -> impl Strategy<Value = FrameKind> {
            prop_oneof![
                Just(FrameKind::Control),
                Just(FrameKind::Data),
                Just(FrameKind::Event)
            ]
        }

        proptest! {
            #![proptest_config(ProptestConfig { cases: 256, failure_persistence: None, ..ProptestConfig::default() })]

            /// Any 9 bytes decode iff the kind byte is known, and then encode back to themselves.
            #[test]
            fn header_decode_encode_is_identity(buf in any::<[u8; FRAME_HEADER_LEN]>()) {
                match FrameHeader::decode(&buf) {
                    Ok(h) => {
                        prop_assert!(buf[0] < 3);
                        prop_assert_eq!(h.encode(), buf);
                    }
                    Err(ProtocolError::UnknownFrameKind(k)) => {
                        prop_assert!(buf[0] >= 3);
                        prop_assert_eq!(k, buf[0]);
                    }
                }
            }

            /// A sequence of written frames reads back frame for frame, then a clean end.
            #[test]
            fn written_frames_read_back(
                frames in prop::collection::vec(
                    (kind(), any::<u32>(), prop::collection::vec(any::<u8>(), 0..300)),
                    0..8,
                )
            ) {
                let mut wire = Vec::new();
                for (k, id, payload) in &frames {
                    write_frame(&mut wire, *k, *id, payload).unwrap();
                }
                let total: usize = frames.iter().map(|f| FRAME_HEADER_LEN + f.2.len()).sum();
                prop_assert_eq!(wire.len(), total);
                let mut input = io::Cursor::new(wire);
                for (k, id, payload) in &frames {
                    let (h, p) = read_frame(&mut input).unwrap().unwrap();
                    prop_assert_eq!((h.kind, h.correlation_id, h.payload_len as usize), (*k, *id, payload.len()));
                    prop_assert_eq!(&p, payload);
                }
                prop_assert!(read_frame(&mut input).unwrap().is_none());
            }

            /// Cutting a written frame anywhere: inside the header it reads as the end of the
            /// stream (current behaviour, #1047), inside the body it is an
            /// `UnexpectedEof` error, and only the whole frame reads as a frame.
            #[test]
            fn a_cut_frame_is_never_read_as_a_frame(
                k in kind(),
                payload in prop::collection::vec(any::<u8>(), 0..64),
                cut in any::<prop::sample::Index>(),
            ) {
                let mut wire = Vec::new();
                write_frame(&mut wire, k, 1, &payload).unwrap();
                let at = cut.index(wire.len() + 1);
                let mut input = io::Cursor::new(&wire[..at]);
                let got = read_frame(&mut input);
                if at < FRAME_HEADER_LEN {
                    prop_assert!(got.unwrap().is_none());
                } else if at < wire.len() {
                    prop_assert_eq!(got.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
                } else {
                    prop_assert_eq!(got.unwrap().unwrap().1, payload);
                }
            }

            /// Requests and responses survive a JSON round trip on the control plane.
            #[test]
            fn control_envelopes_round_trip(
                id in any::<u32>(),
                method in ".{0,16}",
                n in any::<i64>(),
                offset in proptest::option::of(any::<u64>()),
                ok in any::<bool>(),
            ) {
                let req = Request { id, method: method.clone(), params: serde_json::json!({"n": n}) };
                let back: Request = serde_json::from_slice(&serde_json::to_vec(&req).unwrap()).unwrap();
                prop_assert_eq!((back.id, back.method, back.params), (id, method, req.params));

                let resp = if ok {
                    Response::success(id, serde_json::json!(n))
                } else {
                    Response::failure(id, WireError { code: WireErrorCode::Parse, message: "m".into(), offset })
                };
                let back: Response = serde_json::from_slice(&serde_json::to_vec(&resp).unwrap()).unwrap();
                prop_assert_eq!((back.id, back.ok), (id, ok));
                prop_assert_eq!(back.result, ok.then(|| serde_json::json!(n)));
                prop_assert_eq!(back.error.map(|e| (e.code, e.offset)), (!ok).then_some((WireErrorCode::Parse, offset)));
            }
        }
    }
}

#[cfg(test)]
bitvue_test_alloc::install!();
