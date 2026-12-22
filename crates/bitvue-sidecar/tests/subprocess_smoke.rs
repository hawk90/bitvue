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

    const REJECTIONS: [&str; 7] = [
        "malformed request: key must be a string at line 1 column 2",
        "malformed request: missing field `method` at line 1 column 8",
        "malformed request: invalid type: integer `2`, expected a string at line 1 column 4",
        "malformed request: invalid type: null, expected struct Request at line 1 column 4",
        "malformed request: EOF while parsing a value at line 1 column 0",
        "malformed request: invalid value: integer `99999999999`, expected u32 at line 1 column 17",
        "unknown frame kind byte: 9",
    ];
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
        // The exact bytes (#556 characterization): code, message and no offset.
        assert_eq!(
            String::from_utf8(payload).unwrap(),
            format!(
                r#"{{"id":{cid},"ok":false,"error":{{"code":"INVALID_DATA","message":"{}"}}}}"#,
                REJECTIONS[n]
            ),
            "frame {n}"
        );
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

/// Spawns the real sidecar with piped stdio and the given extra environment.
fn spawn_sidecar(env: &[(&str, &str)]) -> std::process::Child {
    let mut command = Command::new(env!("CARGO_BIN_EXE_bitvue-sidecar"));
    for (key, value) in env {
        command.env(key, value);
    }
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn bitvue-sidecar binary")
}

/// Every reply frame on a channel, so a missing one fails after a timeout instead of hanging.
fn reply_channel<R: Read + Send + 'static>(
    mut stdout: R,
) -> std::sync::mpsc::Receiver<(FrameHeader, Vec<u8>)> {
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
    rx
}

fn next_response(rx: &std::sync::mpsc::Receiver<(FrameHeader, Vec<u8>)>, what: &str) -> Response {
    let (header, body) = rx
        .recv_timeout(std::time::Duration::from_secs(60))
        .unwrap_or_else(|_| panic!("no reply within 60s for {what}"));
    assert_eq!(header.kind, FrameKind::Control, "{what}");
    let response: Response = serde_json::from_slice(&body).unwrap();
    assert_eq!(header.correlation_id, response.id, "{what}");
    response
}

/// #572, concurrency + cancellation through the real process: `spawn_request` runs at most 16
/// requests at once (`MAX_CONCURRENT_REQUESTS`); a request cancelled while it waits for a slot,
/// or before its worker even started, never runs and is answered `CANCELLED "cancelled before
/// execution started"`; finished requests leave the cancel registry.
///
/// Every request is an `open_stream` on a FIFO, which blocks in `open(2)` until a writer appears,
/// so whatever requests take the slots hold them until the test releases the FIFO. 16 are sent
/// to fill the slots, 8 more queue behind them, then all 24 are cancelled, and 32 more are each
/// sent together with their cancel in one write (usually cancelled before their worker starts).
/// The outcome does not depend on scheduling: at most 16 of the 56 ever run, every other one is
/// answered with the cancel reply, and nothing but a cancel reply arrives before the release.
#[cfg(unix)]
#[test]
fn requests_cancelled_while_waiting_for_a_slot_never_run() {
    const SLOTS: usize = 16; // request_dispatch::MAX_CONCURRENT_REQUESTS
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("blocks.ivf");
    let made = Command::new("mkfifo").arg(&fifo).status().unwrap();
    assert!(made.success());
    let open_fifo = |out: &mut Vec<u8>, id: u32| {
        let stream = if id.is_multiple_of(2) { "A" } else { "B" };
        let params = serde_json::json!({"stream": stream, "path": fifo.to_str().unwrap()});
        write_request(out, id, "open_stream", params);
    };
    let cancel = |out: &mut Vec<u8>, id: u32| {
        write_request(
            out,
            1000 + id,
            "cancel_request",
            serde_json::json!({"target_id": id}),
        );
    };

    let mut child = spawn_sidecar(&[]);
    let mut stdin = child.stdin.take().unwrap();
    let rx = reply_channel(child.stdout.take().unwrap());
    // The timing below counts from when the sidecar reads, so wait until it is up: the first
    // start of a freshly built binary can take seconds (macOS scans it).
    write_request(
        &mut stdin,
        999,
        "hello",
        serde_json::json!({"client_version": "t"}),
    );
    assert!(next_response(&rx, "hello").ok);
    let mut send = |bytes: Vec<u8>| {
        stdin.write_all(&bytes).unwrap();
        stdin.flush().unwrap();
    };

    let holders: Vec<u32> = (1..=SLOTS as u32).collect();
    let queued: Vec<u32> = (101..=108).collect();
    let raced: Vec<u32> = (201..=232).collect();
    let mut buf = Vec::new();
    holders.iter().for_each(|&id| open_fifo(&mut buf, id));
    send(std::mem::take(&mut buf));
    // Time for the 16 workers to take every slot and block in open(2) ...
    std::thread::sleep(std::time::Duration::from_millis(500));
    queued.iter().for_each(|&id| open_fifo(&mut buf, id));
    send(std::mem::take(&mut buf));
    // ... and for the next 8 to reach the slot wait.
    std::thread::sleep(std::time::Duration::from_millis(200));
    holders
        .iter()
        .chain(&queued)
        .for_each(|&id| cancel(&mut buf, id));
    for &id in &raced {
        open_fifo(&mut buf, id);
        cancel(&mut buf, id);
    }
    send(std::mem::take(&mut buf));

    // Every cancel is answered by the reader loop itself and finds its target registered
    // (registration happens before the reader reads the next frame).
    let is_cancel_reply = |response: &Response| {
        let error = response.error.as_ref().expect("a failure");
        assert!(!response.ok);
        assert_eq!(error.code, WireErrorCode::Cancelled, "{response:?}");
        assert_eq!(error.message, "cancelled before execution started");
        assert_eq!(error.offset, None);
    };
    let all = holders.len() + queued.len() + raced.len();
    let mut answered = std::collections::HashMap::new();
    let mut cancel_acks = 0;
    while cancel_acks < all {
        let response = next_response(&rx, "a cancel ack");
        if response.id >= 1000 {
            assert!(response.ok, "{response:?}");
            assert_eq!(response.result.unwrap(), serde_json::json!({"found": true}));
            cancel_acks += 1;
        } else {
            // A request that ran cannot finish while its FIFO blocks.
            is_cancel_reply(&response);
            assert!(
                raced.contains(&response.id),
                "{response:?} was answered without a slot"
            );
            answered.insert(response.id, response);
        }
    }

    // Release the FIFO: a writer open completes every blocked reader's open(2); closing it gives
    // EOF. Repeat until everything is answered, in case a worker reaches open(2) late.
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let releaser = {
        let (stop, fifo) = (std::sync::Arc::clone(&stop), fifo.clone());
        std::thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                drop(std::fs::OpenOptions::new().write(true).open(&fifo));
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        })
    };
    while answered.len() < all {
        let response = next_response(&rx, "a request after the release");
        let id = response.id;
        assert!(
            answered.insert(id, response).is_none(),
            "{id} answered twice"
        );
    }
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    // The releaser may be blocked in a writer open with no reader left: give it one.
    let _reader = {
        use std::os::unix::fs::OpenOptionsExt;
        #[cfg(target_os = "linux")]
        const O_NONBLOCK: i32 = 0o4000;
        #[cfg(not(target_os = "linux"))]
        const O_NONBLOCK: i32 = 0x0004;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(O_NONBLOCK)
            .open(&fifo)
    };
    releaser.join().unwrap();

    let mut ran = 0;
    for response in answered.values() {
        if response.ok {
            // Ran to completion: open(2) returned, and the FIFO's empty contents fail the open.
            assert_eq!(
                response.result.as_ref().unwrap()["events"][0]["type"],
                "DiagnosticAdded"
            );
            ran += 1;
        } else {
            is_cancel_reply(response);
        }
    }
    // Normally exactly the 16 holders run; under heavy load a holder can still be waiting for its
    // slot when the cancels arrive, so only the bound is asserted.
    assert!(
        ran <= SLOTS,
        "{ran} requests ran, more than the {SLOTS} slots: {answered:#?}"
    );
    assert!(ran > 0, "nothing ran: the slots were never held");

    // Finished requests left the registry: a cancel for any of them finds nothing.
    for (n, id) in [1, 101, 201].into_iter().enumerate() {
        let cid = 5000 + n as u32;
        write_request(
            &mut stdin,
            cid,
            "cancel_request",
            serde_json::json!({"target_id": id}),
        );
        let late = next_response(&rx, "a late cancel");
        assert_eq!(
            late.result.unwrap(),
            serde_json::json!({"found": false}),
            "{id}"
        );
    }

    drop(stdin);
    assert!(child.wait().unwrap().success());
}

/// #572, error injection: every write of a worker's reply fails (stdout is a pipe nobody reads,
/// so `write(2)` gives EPIPE). The sidecar logs one line per request -- one, not one per frame,
/// for a two-frame `get_hex_range` reply -- keeps reading, and still exits cleanly on stdin EOF.
///
/// The pipe is a FIFO whose ends are opened with `O_CLOEXEC` atomically, then the read end is
/// closed. A plain `Stdio::piped()` read end would not do: on macOS its close-on-exec flag is set
/// after creation, so a child another test spawns at that moment can inherit it and keep the
/// pipe readable. A read-only stdout would not do either: Rust's stdout treats EBADF as success.
#[cfg(unix)]
#[test]
fn a_reply_that_cannot_be_written_is_logged_once_and_the_sidecar_carries_on() {
    use std::os::unix::fs::OpenOptionsExt;
    #[cfg(target_os = "linux")]
    const O_NONBLOCK: i32 = 0o4000;
    #[cfg(not(target_os = "linux"))]
    const O_NONBLOCK: i32 = 0x0004;
    let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test_data/av1_test.ivf");
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("stdout");
    assert!(Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap()
        .success());
    let read_end = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(O_NONBLOCK)
        .open(&fifo)
        .unwrap();
    let write_end = std::fs::OpenOptions::new().write(true).open(&fifo).unwrap();
    drop(read_end); // nobody can read the child's stdout from here on
    let mut child = Command::new(env!("CARGO_BIN_EXE_bitvue-sidecar"))
        .stdin(Stdio::piped())
        .stdout(Stdio::from(write_end))
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn bitvue-sidecar binary");
    let mut stdin = child.stdin.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let (tx, lines) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        use std::io::BufRead;
        for line in std::io::BufReader::new(stderr).lines() {
            if tx.send(line.unwrap()).is_err() {
                break;
            }
        }
    });
    // Every "error writing" line in order: the next one must be for `method`.
    let next_write_error = |method: &str| loop {
        let line = lines
            .recv_timeout(std::time::Duration::from_secs(60))
            .unwrap_or_else(|_| panic!("no write error logged for {method}"));
        if line.contains("error writing") {
            let prefix = format!("bitvue-sidecar: error writing response for {method}: ");
            assert!(
                line.starts_with(&prefix),
                "expected {prefix:?}, got {line:?}"
            );
            return;
        }
    };

    write_request(
        &mut stdin,
        1,
        "open_stream",
        serde_json::json!({"stream": "A", "path": fixture}),
    );
    next_write_error("open_stream");
    // open_stream has run (its reply was attempted), so get_hex_range answers with two frames.
    write_request(
        &mut stdin,
        2,
        "get_hex_range",
        serde_json::json!({"stream": "A", "offset": 0, "len": 16}),
    );
    next_write_error("get_hex_range");
    write_request(
        &mut stdin,
        3,
        "hello",
        serde_json::json!({"client_version": "x"}),
    );
    next_write_error("hello");

    drop(stdin);
    assert!(child.wait().unwrap().success());
    let rest: Vec<String> = lines.iter().collect();
    assert!(
        !rest.iter().any(|l| l.contains("error writing")),
        "a reply's failed write was logged more than once: {rest:?}"
    );
}

/// #572: a `BITVUE_REQUEST_DEADLINE_MS` that is not a whole number of milliseconds is ignored
/// (the 10-minute default applies), rather than becoming a zero deadline that fails every request.
#[test]
fn an_unparsable_deadline_override_falls_back_to_the_default() {
    for value in ["abc", "-1", "1.5", ""] {
        let mut child = spawn_sidecar(&[("BITVUE_REQUEST_DEADLINE_MS", value)]);
        let mut stdin = child.stdin.take().unwrap();
        let rx = reply_channel(child.stdout.take().unwrap());
        let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test_data/av1_test.ivf");
        write_request(
            &mut stdin,
            1,
            "open_stream",
            serde_json::json!({"stream": "A", "path": fixture}),
        );
        assert!(next_response(&rx, "open_stream").ok, "{value:?}");
        write_request(
            &mut stdin,
            2,
            "get_thumbnails",
            serde_json::json!({"stream": "A", "frame_indices": [0, 1, 2]}),
        );
        let response = next_response(&rx, "get_thumbnails");
        // Not indexed yet is a domain answer; a deadline error is what must not appear.
        if let Some(error) = &response.error {
            assert!(!error.message.contains("deadline"), "{value:?}: {error:?}");
        }
        drop(stdin);
        assert!(child.wait().unwrap().success());
    }
}

/// #832 through the real process: the 250-frame fixture opened as both A and B, compared end to
/// end. Identical streams have no diff after all 250 pairs; offset +1 pairs neighbouring frames,
/// which differ from frame 0 on, and the heatmap for that pair is not flat. Decoding every pair
/// from the stream start took 100-350 s in a debug build (two minutes in release); one decode
/// per packet takes about a second, so the reply comes well inside the bound.
#[test]
fn the_a_b_scan_over_a_whole_stream_answers_in_linear_time() {
    let mut child = spawn_sidecar(&[]);
    let mut stdin = child.stdin.take().unwrap();
    let rx = reply_channel(child.stdout.take().unwrap());
    let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test_data/av1_test.ivf");
    let mut id = 0;
    let mut call = |method: &str, params: serde_json::Value| {
        id += 1;
        write_request(&mut stdin, id, method, params);
        let response = next_response(&rx, method);
        assert!(response.ok, "{method}: {response:?}");
        response.result.unwrap()
    };
    for stream in ["A", "B"] {
        call(
            "open_stream",
            serde_json::json!({"stream": stream, "path": fixture}),
        );
        call("index_stream", serde_json::json!({"stream": stream}));
    }
    let summary = call("create_compare_workspace", serde_json::json!({}));
    assert_eq!(summary["total_frames"], 250);

    let started = std::time::Instant::now();
    let same = call("find_first_diff_frame_ab", serde_json::json!({}));
    let elapsed = started.elapsed();
    assert_eq!(
        same,
        serde_json::json!({"frame_index": null, "total_checked": 250})
    );
    assert!(elapsed < std::time::Duration::from_secs(60), "{elapsed:?}");

    call("set_manual_offset", serde_json::json!({"offset": 1}));
    let shifted = call("find_first_diff_frame_ab", serde_json::json!({}));
    assert_eq!(
        shifted,
        serde_json::json!({"frame_index": 0, "total_checked": 1})
    );
    let heatmap = call(
        "get_diff_frame",
        serde_json::json!({"stream_a_frame_idx": 248, "mode": "abs"}),
    );
    assert!(heatmap["max_value"].as_f64().unwrap() > 0.0, "{heatmap}");
    drop(stdin);
    assert!(child.wait().unwrap().success());
}

bitvue_test_alloc::install!();

/// An H.264 Annex B clip through the real process: indexed into frames, a syntax tree, verified
/// macroblock grids (QP values as a data frame), and a clear "no decoder" answer for the
/// decoded picture.
#[test]
fn an_avc_clip_is_indexed_and_analysed_but_not_decoded() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test_data/avc_test.h264");
    let mut child = spawn_sidecar(&[]);
    let mut stdin = child.stdin.take().unwrap();
    let rx = reply_channel(child.stdout.take().unwrap());
    let mut id = 0;
    let mut call = |method: &str, params: serde_json::Value| {
        id += 1;
        write_request(&mut stdin, id, method, params);
        next_response(&rx, method)
    };

    assert!(
        call(
            "hello",
            serde_json::json!({"client_version": "0.1.0-smoke"})
        )
        .ok
    );
    assert!(
        call(
            "open_stream",
            serde_json::json!({"stream": "A", "path": path})
        )
        .ok
    );
    let index = call("index_stream", serde_json::json!({"stream": "A"}));
    assert!(index.ok, "{index:?}");

    let info = call("get_stream_info", serde_json::json!({"stream": "A"}))
        .result
        .unwrap();
    assert_eq!(info["container"]["codec"], "avc");
    assert_eq!(info["container"]["width"], 320);
    assert_eq!(info["decode_available"], false);

    let chunk = call(
        "get_frames_chunk",
        serde_json::json!({"stream": "A", "offset": 0, "limit": 100}),
    )
    .result
    .unwrap();
    assert_eq!(chunk["total_count"], 30);
    let units = chunk["units"].as_array().unwrap();
    assert_eq!(units[0]["frame_type"], "IDR");
    assert_eq!(units[0]["poc"], 0);
    assert_eq!(units[0]["display_order"], 0);
    assert!(units.iter().all(|u| u["pts"].is_null()));

    let syntax = call(
        "get_frame_syntax",
        serde_json::json!({"stream": "A", "frame_index": 0}),
    );
    assert!(syntax.ok, "{syntax:?}");
    let tree = syntax.result.unwrap();
    assert_eq!(tree["name"], "Frame 0");
    let provenance = tree["children"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "decode_provenance")
        .unwrap();
    assert_eq!(provenance["value"], "verified");

    id += 1;
    write_request(
        &mut stdin,
        id,
        "get_frame_analysis",
        serde_json::json!({"frame_index": 0}),
    );
    let analysis = next_response(&rx, "get_frame_analysis");
    assert!(analysis.ok, "{analysis:?}");
    let result = analysis.result.unwrap();
    assert_eq!(result["provenance"], "verified");
    assert_eq!(result["qp_grid"]["missing"], i16::MIN);
    let (header, qp_bytes) = rx
        .recv_timeout(std::time::Duration::from_secs(60))
        .expect("the QP data frame");
    assert_eq!(header.kind, FrameKind::Data);
    assert_eq!(qp_bytes.len(), 300 * 2);

    id += 1;
    write_request(
        &mut stdin,
        id,
        "get_decoded_frame_yuv",
        serde_json::json!({"stream": "A", "frame_index": 0}),
    );
    let decoded = next_response(&rx, "get_decoded_frame_yuv");
    assert_eq!(decoded.error.unwrap().code, WireErrorCode::UnsupportedCodec);

    drop(stdin);
    let status = child.wait().expect("sidecar process failed to exit");
    assert!(status.success(), "sidecar exited with {status:?}");
}

/// An H.265 Annex B clip through the real process: indexed into pictures with their NAL unit
/// types, a syntax tree, verified coding unit grids (QP values as a data frame), no motion
/// vector, and a clear "no decoder" answer for the decoded picture.
#[test]
fn an_hevc_clip_is_indexed_and_analysed_but_not_decoded() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../test_data/hevc_test.hevc"
    );
    let mut child = spawn_sidecar(&[]);
    let mut stdin = child.stdin.take().unwrap();
    let rx = reply_channel(child.stdout.take().unwrap());
    let mut id = 0;
    let mut call = |method: &str, params: serde_json::Value| {
        id += 1;
        write_request(&mut stdin, id, method, params);
        next_response(&rx, method)
    };

    assert!(
        call(
            "hello",
            serde_json::json!({"client_version": "0.1.0-smoke"})
        )
        .ok
    );
    assert!(
        call(
            "open_stream",
            serde_json::json!({"stream": "A", "path": path})
        )
        .ok
    );
    let index = call("index_stream", serde_json::json!({"stream": "A"}));
    assert!(index.ok, "{index:?}");

    let info = call("get_stream_info", serde_json::json!({"stream": "A"}))
        .result
        .unwrap();
    assert_eq!(info["container"]["codec"], "hevc");
    assert_eq!(info["container"]["width"], 320);
    assert_eq!(info["decode_available"], false);

    let chunk = call(
        "get_frames_chunk",
        serde_json::json!({"stream": "A", "offset": 0, "limit": 100}),
    )
    .result
    .unwrap();
    assert_eq!(chunk["total_count"], 30);
    let units = chunk["units"].as_array().unwrap();
    assert_eq!(units[0]["frame_type"], "IDR");
    assert_eq!(units[0]["picture_type"], "IDR_N_LP");
    assert_eq!(units[0]["poc"], 0);
    assert_eq!(units[0]["display_order"], 0);
    assert_eq!(units[0]["temporal_id"], 0);
    assert!(units.iter().all(|u| u["pts"].is_null()));

    let syntax = call(
        "get_frame_syntax",
        serde_json::json!({"stream": "A", "frame_index": 0}),
    );
    assert!(syntax.ok, "{syntax:?}");
    let tree = syntax.result.unwrap();
    assert_eq!(tree["name"], "Frame 0");
    let provenance = tree["children"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "decode_provenance")
        .unwrap();
    assert_eq!(provenance["value"], "verified");

    id += 1;
    write_request(
        &mut stdin,
        id,
        "get_frame_analysis",
        serde_json::json!({"frame_index": 3}),
    );
    let analysis = next_response(&rx, "get_frame_analysis");
    assert!(analysis.ok, "{analysis:?}");
    let result = analysis.result.unwrap();
    assert_eq!(result["provenance"], "verified");
    assert_eq!(result["qp_grid"]["missing"], i16::MIN);
    assert_eq!(result["partition_grid"]["sb_size"], 64);
    assert!(result["mv_grid"]["mv_l0"]
        .as_array()
        .unwrap()
        .iter()
        .all(|v| v["dx_qpel"] == i32::MAX));
    let (header, qp_bytes) = rx
        .recv_timeout(std::time::Duration::from_secs(60))
        .expect("the QP data frame");
    assert_eq!(header.kind, FrameKind::Data);
    assert_eq!(qp_bytes.len(), 40 * 30 * 2);

    id += 1;
    write_request(
        &mut stdin,
        id,
        "get_decoded_frame_yuv",
        serde_json::json!({"stream": "A", "frame_index": 0}),
    );
    let decoded = next_response(&rx, "get_decoded_frame_yuv");
    assert_eq!(decoded.error.unwrap().code, WireErrorCode::UnsupportedCodec);

    drop(stdin);
    let status = child.wait().expect("sidecar process failed to exit");
    assert!(status.success(), "sidecar exited with {status:?}");
}

/// An H.266 Annex B clip through the real process: indexed into pictures in FFmpeg's count with
/// their NAL unit types and POCs, a syntax tree, verified coding unit grids (QP values as a data
/// frame), no motion vector, and a clear "no decoder" answer for the decoded picture.
#[test]
fn a_vvc_clip_is_indexed_and_analysed_but_not_decoded() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../test_data/vvc_vvenc_64x64_cra_rasl.266"
    );
    let mut child = spawn_sidecar(&[]);
    let mut stdin = child.stdin.take().unwrap();
    let rx = reply_channel(child.stdout.take().unwrap());
    let mut id = 0;
    let mut call = |method: &str, params: serde_json::Value| {
        id += 1;
        write_request(&mut stdin, id, method, params);
        next_response(&rx, method)
    };

    assert!(
        call(
            "hello",
            serde_json::json!({"client_version": "0.1.0-smoke"})
        )
        .ok
    );
    assert!(
        call(
            "open_stream",
            serde_json::json!({"stream": "A", "path": path})
        )
        .ok
    );
    let index = call("index_stream", serde_json::json!({"stream": "A"}));
    assert!(index.ok, "{index:?}");

    let info = call("get_stream_info", serde_json::json!({"stream": "A"}))
        .result
        .unwrap();
    assert_eq!(info["container"]["codec"], "vvc");
    assert_eq!(info["container"]["width"], 64);
    assert_eq!(info["decode_available"], false);

    let chunk = call(
        "get_frames_chunk",
        serde_json::json!({"stream": "A", "offset": 0, "limit": 100}),
    )
    .result
    .unwrap();
    assert_eq!(chunk["total_count"], 34);
    let units = chunk["units"].as_array().unwrap();
    assert_eq!(units[0]["frame_type"], "IDR");
    assert_eq!(units[0]["picture_type"], "IDR_W_RADL");
    assert_eq!(units[0]["poc"], 15);
    assert_eq!(units[0]["display_order"], 15);
    assert_eq!(units[16]["frame_type"], "CRA");
    assert_eq!(units[17]["picture_type"], "RASL_NUT");
    assert!(units.iter().all(|u| u["pts"].is_null()));

    let syntax = call(
        "get_frame_syntax",
        serde_json::json!({"stream": "A", "frame_index": 0}),
    );
    assert!(syntax.ok, "{syntax:?}");
    let tree = syntax.result.unwrap();
    assert_eq!(tree["name"], "Frame 0");
    let provenance = tree["children"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "decode_provenance")
        .unwrap();
    assert_eq!(provenance["value"], "verified");

    id += 1;
    write_request(
        &mut stdin,
        id,
        "get_frame_analysis",
        serde_json::json!({"frame_index": 3}),
    );
    let analysis = next_response(&rx, "get_frame_analysis");
    assert!(analysis.ok, "{analysis:?}");
    let result = analysis.result.unwrap();
    assert_eq!(result["provenance"], "verified");
    assert_eq!(result["qp_grid"]["missing"], i16::MIN);
    assert!(result["mv_grid"]["mv_l0"]
        .as_array()
        .unwrap()
        .iter()
        .all(|v| v["dx_qpel"] == i32::MAX));
    let cells = result["qp_grid"]["grid_w"].as_u64().unwrap()
        * result["qp_grid"]["grid_h"].as_u64().unwrap();
    assert!(cells > 0);
    let (header, qp_bytes) = rx
        .recv_timeout(std::time::Duration::from_secs(60))
        .expect("the QP data frame");
    assert_eq!(header.kind, FrameKind::Data);
    assert_eq!(qp_bytes.len() as u64, cells * 2);

    id += 1;
    write_request(
        &mut stdin,
        id,
        "get_decoded_frame_yuv",
        serde_json::json!({"stream": "A", "frame_index": 0}),
    );
    let decoded = next_response(&rx, "get_decoded_frame_yuv");
    assert_eq!(decoded.error.unwrap().code, WireErrorCode::UnsupportedCodec);

    drop(stdin);
    let status = child.wait().expect("sidecar process failed to exit");
    assert!(status.success(), "sidecar exited with {status:?}");
}

/// A VP9 IVF clip through the real process: indexed as VP9 (not AV1) into FFmpeg's 30 frames
/// with their types, references and timestamps, a syntax tree with the uncompressed header and
/// a scaffold provenance, a scaffold analysis with no grid, and a clear "no decoder" answer for
/// the decoded picture (#576, #643).
#[test]
fn a_vp9_clip_is_indexed_and_analysed_but_not_decoded() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test_data/vp9_test.ivf");
    let mut child = spawn_sidecar(&[]);
    let mut stdin = child.stdin.take().unwrap();
    let rx = reply_channel(child.stdout.take().unwrap());
    let mut id = 0;
    let mut call = |method: &str, params: serde_json::Value| {
        id += 1;
        write_request(&mut stdin, id, method, params);
        next_response(&rx, method)
    };

    assert!(
        call(
            "hello",
            serde_json::json!({"client_version": "0.1.0-smoke"})
        )
        .ok
    );
    assert!(
        call(
            "open_stream",
            serde_json::json!({"stream": "A", "path": path})
        )
        .ok
    );
    let index = call("index_stream", serde_json::json!({"stream": "A"}));
    assert!(index.ok, "{index:?}");

    let info = call("get_stream_info", serde_json::json!({"stream": "A"}))
        .result
        .unwrap();
    assert_eq!(info["container"]["codec"], "vp9");
    assert_eq!(info["container"]["width"], 320);
    assert_eq!(info["decode_available"], false);

    let chunk = call(
        "get_frames_chunk",
        serde_json::json!({"stream": "A", "offset": 0, "limit": 100}),
    )
    .result
    .unwrap();
    assert_eq!(chunk["total_count"], 30);
    let units = chunk["units"].as_array().unwrap();
    // #576: the key frame is a key frame, the others are typed (never "?").
    assert_eq!(units[0]["frame_type"], "I");
    assert_eq!(units[0]["picture_type"], "KEY_FRAME");
    assert!(units[1..].iter().all(|u| u["frame_type"] == "P"));
    assert_eq!(units[2]["ref_slots"], serde_json::json!([0, 1, 2]));
    assert!(units[2]["ref_frames"]
        .as_array()
        .is_some_and(|r| !r.is_empty()));
    for (i, u) in units.iter().enumerate() {
        assert_eq!(u["display_order"], i);
        assert_eq!(u["pts"], i);
    }

    let syntax = call(
        "get_frame_syntax",
        serde_json::json!({"stream": "A", "frame_index": 0}),
    );
    assert!(syntax.ok, "{syntax:?}");
    let tree = syntax.result.unwrap();
    assert_eq!(tree["name"], "Frame 0");
    let child_named = |name: &str| {
        tree["children"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .cloned()
            .unwrap_or_else(|| panic!("no {name}"))
    };
    assert_eq!(child_named("decode_provenance")["value"], "scaffold");
    let header = child_named("uncompressed_header");
    assert!(header["children"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["name"] == "base_q_idx"));

    id += 1;
    write_request(
        &mut stdin,
        id,
        "get_frame_analysis",
        serde_json::json!({"frame_index": 3}),
    );
    let analysis = next_response(&rx, "get_frame_analysis");
    assert!(analysis.ok, "{analysis:?}");
    let result = analysis.result.unwrap();
    assert_eq!(result["provenance"], "scaffold");
    assert_eq!(result["width"], 320);
    assert!(result.get("qp_grid").is_none() && result.get("mv_grid").is_none());
    let (header, qp_bytes) = rx
        .recv_timeout(std::time::Duration::from_secs(60))
        .expect("the (empty) QP data frame");
    assert_eq!(header.kind, FrameKind::Data);
    assert!(qp_bytes.is_empty());

    id += 1;
    write_request(
        &mut stdin,
        id,
        "get_decoded_frame_yuv",
        serde_json::json!({"stream": "A", "frame_index": 0}),
    );
    let decoded = next_response(&rx, "get_decoded_frame_yuv");
    assert_eq!(decoded.error.unwrap().code, WireErrorCode::UnsupportedCodec);

    drop(stdin);
    let status = child.wait().expect("sidecar process failed to exit");
    assert!(status.success(), "sidecar exited with {status:?}");
}
