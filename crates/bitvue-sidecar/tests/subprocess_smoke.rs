//! Real subprocess smoke test: builds and runs the actual compiled `bitvue-sidecar` binary and
//! drives it over real OS pipes (not `Cursor`, unlike the unit tests in `src/main.rs`) —
//! `hello` → `open_stream` → `get_hex_range`, verifying the data-plane bytes come back
//! byte-exact from the real process boundary.
//!
//! Lives under `tests/` (an integration test target) rather than `src/main.rs`'s `#[cfg(test)]`
//! module because `env!("CARGO_BIN_EXE_bitvue-sidecar")` is only populated by Cargo for
//! integration test / example / bench targets of a package that has a `[[bin]]` — not for the
//! bin target's own unit tests.

use std::io::{Read, Write};
use std::process::{Command, Stdio};

use bitvue_protocol::{FrameHeader, FrameKind, Request, Response, WireErrorCode, FRAME_HEADER_LEN};

fn write_request<W: Write>(writer: &mut W, id: u32, method: &str, params: serde_json::Value) {
    let request = Request {
        id,
        method: method.to_string(),
        params,
    };
    let body = serde_json::to_vec(&request).unwrap();
    let header = FrameHeader {
        kind: FrameKind::Control,
        correlation_id: id,
        payload_len: body.len() as u32,
    };
    writer.write_all(&header.encode()).unwrap();
    writer.write_all(&body).unwrap();
    writer.flush().unwrap();
}

fn read_frame_blocking<R: Read>(reader: &mut R) -> (FrameHeader, Vec<u8>) {
    let mut header_buf = [0u8; FRAME_HEADER_LEN];
    reader
        .read_exact(&mut header_buf)
        .expect("expected a response frame header, got EOF/short read");
    let header = FrameHeader::decode(&header_buf).unwrap();
    let mut payload = vec![0u8; header.payload_len as usize];
    reader.read_exact(&mut payload).unwrap();
    (header, payload)
}

#[test]
fn subprocess_smoke_hello_open_stream_get_hex_range() {
    let known_bytes: Vec<u8> = (0u8..=255).collect();
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(&known_bytes).unwrap();

    let bin = env!("CARGO_BIN_EXE_bitvue-sidecar");
    let mut child = Command::new(bin)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn bitvue-sidecar binary");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();

    write_request(
        &mut stdin,
        1,
        "hello",
        serde_json::json!({"client_version": "0.1.0-smoke"}),
    );
    let (header, body) = read_frame_blocking(&mut stdout);
    assert_eq!(header.kind, FrameKind::Control);
    let response: Response = serde_json::from_slice(&body).unwrap();
    assert!(response.ok, "hello failed: {response:?}");

    write_request(
        &mut stdin,
        2,
        "open_stream",
        serde_json::json!({"stream": "A", "path": file.path().to_str().unwrap()}),
    );
    let (header, body) = read_frame_blocking(&mut stdout);
    assert_eq!(header.kind, FrameKind::Control);
    let response: Response = serde_json::from_slice(&body).unwrap();
    assert!(response.ok, "open_stream failed: {response:?}");
    let events = response.result.unwrap()["events"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(events[0]["type"], "ModelUpdated");

    let offset: u64 = 5;
    let len: usize = 20;
    write_request(
        &mut stdin,
        3,
        "get_hex_range",
        serde_json::json!({"stream": "A", "offset": offset, "len": len}),
    );
    let (ctrl_header, ctrl_body) = read_frame_blocking(&mut stdout);
    assert_eq!(ctrl_header.kind, FrameKind::Control);
    assert_eq!(ctrl_header.correlation_id, 3);
    let ctrl_response: Response = serde_json::from_slice(&ctrl_body).unwrap();
    assert!(ctrl_response.ok, "get_hex_range failed: {ctrl_response:?}");
    assert_eq!(
        ctrl_response.result.unwrap(),
        serde_json::json!({"offset": offset, "len": len})
    );

    let (data_header, data_body) = read_frame_blocking(&mut stdout);
    assert_eq!(data_header.kind, FrameKind::Data);
    assert_eq!(data_header.correlation_id, 3);
    assert_eq!(data_body.len(), len);
    assert_eq!(
        data_body,
        known_bytes[offset as usize..offset as usize + len]
    );

    drop(stdin); // close stdin -> sidecar's read loop sees EOF and exits cleanly
    let status = child.wait().expect("sidecar process failed to exit");
    assert!(status.success(), "sidecar exited with {status:?}");
}

/// Regression test for a real bug the concurrency model introduced and this test caught:
/// each request is handled on its own `thread::spawn`ed worker, and Rust does NOT wait for
/// detached threads when `main()` returns — closing stdin right after sending a batch (without
/// reading responses first, the way real pipelined usage would) used to make the process exit
/// before some workers had finished writing, silently losing their responses. Fixed by joining
/// all in-flight `JoinHandle`s before the process exits. This test writes 3 requests back-to-back
/// with **no interleaved reads**, closes stdin immediately, and only then reads — if the join-on-
/// shutdown fix regresses, this fails with fewer than 3 frames on stdout instead of an assertion
/// mismatch, which is exactly what happened when this was first written without the fix.
#[test]
fn all_in_flight_responses_arrive_even_when_stdin_closes_immediately_after() {
    let bin = env!("CARGO_BIN_EXE_bitvue-sidecar");
    let mut child = Command::new(bin)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn bitvue-sidecar binary");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();

    write_request(
        &mut stdin,
        1,
        "hello",
        serde_json::json!({"client_version": "0.1.0-shutdown-race"}),
    );
    write_request(
        &mut stdin,
        2,
        "cancel_request",
        serde_json::json!({"target_id": 999}),
    );
    write_request(
        &mut stdin,
        3,
        "select_frame",
        serde_json::json!({"stream": "A", "frame_index": 5}),
    );
    drop(stdin); // close immediately — no responses read yet, unlike the test above

    let mut seen_ids = std::collections::HashSet::new();
    for _ in 0..3 {
        let (header, body) = read_frame_blocking(&mut stdout);
        assert_eq!(header.kind, FrameKind::Control);
        let response: Response = serde_json::from_slice(&body).unwrap();
        assert!(response.ok, "request {} failed: {response:?}", response.id);
        seen_ids.insert(response.id);
    }
    assert_eq!(seen_ids, std::collections::HashSet::from([1, 2, 3]));

    let status = child.wait().expect("sidecar process failed to exit");
    assert!(status.success(), "sidecar exited with {status:?}");
}

/// #345 end to end: with the deadline forced to 1 ms, a decode-heavy request (`get_thumbnails` on
/// the real AV1 fixture takes far longer) is answered with a deadline error by the real process,
/// the sidecar keeps serving afterwards, and it still exits cleanly on stdin EOF even though the
/// abandoned worker may still be running.
/// #570: a control frame whose body is not a request used to be dropped without a word (the
/// caller waited forever), and a frame with an unknown kind byte ended the whole process. Each is
/// now answered with `INVALID_DATA` under the frame header's correlation id, and the sidecar goes
/// on serving.
#[test]
fn a_frame_that_is_not_a_request_is_answered_with_invalid_data_and_the_sidecar_stays_alive() {
    let bin = env!("CARGO_BIN_EXE_bitvue-sidecar");
    let mut child = Command::new(bin)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn bitvue-sidecar binary");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    // Replies come through a channel so that a dropped frame fails the test after a timeout
    // instead of blocking it (and CI) forever, which is exactly the bug this guards.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut header_buf = [0u8; FRAME_HEADER_LEN];
        while stdout.read_exact(&mut header_buf).is_ok() {
            let header = FrameHeader::decode(&header_buf).unwrap();
            let mut payload = vec![0u8; header.payload_len as usize];
            if stdout.read_exact(&mut payload).is_err() || tx.send((header, payload)).is_err() {
                break;
            }
        }
    });
    let next_reply = |what: String| {
        rx.recv_timeout(std::time::Duration::from_secs(20))
            .unwrap_or_else(|_| panic!("no reply within 20s for {what}: dropped or process gone"))
    };

    let bad_frames: [(u8, &[u8]); 7] = [
        (0, b"{{{{"),
        (0, br#"{"id":7}"#),
        (0, b"[1,2,3]"),
        (0, b"null"),
        (0, b""),
        (0, br#"{"id":99999999999,"method":"hello","params":{}}"#),
        (9, b"abc"),
    ];
    for (n, (kind, body)) in bad_frames.iter().enumerate() {
        let cid = 100 + n as u32;
        stdin.write_all(&[*kind]).unwrap();
        stdin.write_all(&cid.to_le_bytes()).unwrap();
        stdin.write_all(&(body.len() as u32).to_le_bytes()).unwrap();
        stdin.write_all(body).unwrap();
        stdin.flush().unwrap();

        let (header, payload) = next_reply(format!("bad frame {n}"));
        assert_eq!(header.kind, FrameKind::Control, "frame {n}");
        assert_eq!(header.correlation_id, cid, "frame {n}");
        let response: Response = serde_json::from_slice(&payload).unwrap();
        assert_eq!(response.id, cid, "frame {n}");
        assert!(!response.ok, "frame {n}: {response:?}");
        let error = response.error.unwrap();
        assert_eq!(error.code, WireErrorCode::InvalidData, "frame {n}");
        assert!(!error.message.is_empty(), "frame {n}");
    }

    // Still alive and in step with the stream: a real request after all seven is answered.
    write_request(
        &mut stdin,
        1,
        "hello",
        serde_json::json!({"client_version": "0.1.0-smoke"}),
    );
    let (header, body) = next_reply("the final hello".to_string());
    assert_eq!(header.correlation_id, 1);
    let response: Response = serde_json::from_slice(&body).unwrap();
    assert!(response.ok, "hello failed: {response:?}");

    drop(stdin);
    assert!(child.wait().unwrap().success());
}

#[test]
fn request_past_its_deadline_gets_an_error_and_the_sidecar_stays_alive() {
    let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test_data/av1_test.ivf");
    let bin = env!("CARGO_BIN_EXE_bitvue-sidecar");
    let mut child = Command::new(bin)
        .env("BITVUE_REQUEST_DEADLINE_MS", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn bitvue-sidecar binary");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();

    // `hello` finishes inside 1 ms only by luck, so it is not asserted on; just consume it.
    write_request(
        &mut stdin,
        1,
        "hello",
        serde_json::json!({"client_version": "t"}),
    );
    let _ = read_frame_blocking(&mut stdout);

    write_request(
        &mut stdin,
        2,
        "open_stream",
        serde_json::json!({"stream": "A", "path": fixture}),
    );
    let _ = read_frame_blocking(&mut stdout);
    write_request(
        &mut stdin,
        3,
        "index_stream",
        serde_json::json!({"stream": "A"}),
    );
    let _ = read_frame_blocking(&mut stdout);

    // The deadline applies to every request, `open_stream` and `index_stream` included, so on a
    // slow machine they can be answered with a deadline error while their abandoned workers go on
    // and finish later (#430). Until then `get_thumbnails` finds the stream not open or not
    // indexed. Retry until the deadline error itself comes back; the 50-frame decode cannot finish
    // in 1 ms once the stream is ready.
    let started = std::time::Instant::now();
    let mut id = 4;
    loop {
        write_request(
            &mut stdin,
            id,
            "get_thumbnails",
            serde_json::json!({"stream": "A", "frame_indices": (0..50).collect::<Vec<u32>>()}),
        );
        let (_, body) = read_frame_blocking(&mut stdout);
        let response: Response = serde_json::from_slice(&body).unwrap();
        assert_eq!(response.id, id);
        assert!(!response.ok, "expected a deadline error, got {response:?}");
        let last = response.error.unwrap().message;
        id += 1;
        if last.contains("deadline") {
            break;
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(30),
            "no deadline error within 30 s, last error: {last}"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    // Still alive and answering.
    write_request(
        &mut stdin,
        id,
        "cancel_request",
        serde_json::json!({"target_id": 999}),
    );
    let (_, body) = read_frame_blocking(&mut stdout);
    let response: Response = serde_json::from_slice(&body).unwrap();
    assert_eq!(response.id, id);
    assert!(response.ok, "{response:?}");

    drop(stdin);
    let status = child.wait().expect("sidecar process failed to exit");
    assert!(status.success(), "sidecar exited with {status:?}");
}

bitvue_test_alloc::install!();
