use super::av1::*;
use super::frame::*;
use super::packets::*;
use super::{DecodeError, Result};
use bitvue_av1_codec::IvfPacketReader;
use bitvue_engine::limits::MAX_FRAMES_PER_FILE;

#[test]
fn test_decoder_creation() {
    let decoder = Av1Decoder::new();
    assert!(decoder.is_ok());
}

/// `av1_test.ivf` (the crate's oldest clip): every packet decodes to a 320x240 8-bit 4:2:0
/// picture stamped with its packet's timestamp. It used to skip itself when the clip was
/// missing and accept any non-empty result.
#[test]
fn test_decode_ivf_file() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data/av1_test.ivf");
    let data = std::fs::read(&path).unwrap();
    let packets = clip_packets("av1_test.ivf");
    let frames = Av1Decoder::new().unwrap().decode_all(&data).unwrap();
    assert_eq!(frames.len(), packets.len());
    for (i, frame) in frames.iter().enumerate() {
        assert_eq!(
            (
                frame.width,
                frame.height,
                frame.bit_depth,
                frame.chroma_format
            ),
            (320, 240, 8, ChromaFormat::Yuv420),
            "frame {i}"
        );
        assert_eq!(frame.timestamp, i as i64, "frame {i}");
    }
    assert_eq!(frames[0].frame_type, Some(FrameType::Key));
}

/// Plane sizes that fit no format are taken for 4:2:0; one plane without the other is
/// monochrome.
#[test]
fn from_frame_data_guesses_4_2_0_for_an_unknown_size_and_needs_both_planes() {
    let guess = |u: Option<&[u8]>, v: Option<&[u8]>| ChromaFormat::from_frame_data(4, 4, 8, u, v);
    assert_eq!(guess(Some(&[0; 5]), Some(&[0; 5])), ChromaFormat::Yuv420);
    assert_eq!(guess(Some(&[0; 0]), Some(&[0; 0])), ChromaFormat::Yuv420);
    assert_eq!(guess(Some(&[0; 16]), Some(&[0; 16])), ChromaFormat::Yuv444);
    assert_eq!(guess(Some(&[0; 8]), Some(&[0; 8])), ChromaFormat::Yuv422);
    assert_eq!(guess(Some(&[0; 4]), None), ChromaFormat::Monochrome);
    assert_eq!(guess(None, Some(&[0; 4])), ChromaFormat::Monochrome);
    assert_eq!(guess(None, None), ChromaFormat::Monochrome);
}

/// The `Decoder` trait over `Av1Decoder`: a missing timestamp is 0, pictures come out of
/// `get_frame`, a flush forgets the reference state, and `reset` gives a decoder that
/// starts over (a key frame decodes again, an inter frame alone does not).
#[test]
fn the_decoder_trait_drives_dav1d() {
    let packets = clip_packets("av1_aomenc_testsrc2.ivf");
    let mut decoder: Box<dyn crate::traits::Decoder> = Box::new(Av1Decoder::new().unwrap());
    assert_eq!(decoder.codec_type(), crate::traits::Codec::Av1);
    let caps = decoder.capabilities();
    assert_eq!(
        (caps.codec, caps.max_width, caps.max_height, caps.hw_accel),
        (crate::traits::Codec::Av1, 8192, 8192, false)
    );
    assert_eq!(caps.supported_bit_depths, [8, 10, 12]);

    decoder.send_data(&packets[0], None).unwrap();
    let key = decoder.get_frame().unwrap();
    assert_eq!((key.timestamp, key.frame_type), (0, Some(FrameType::Key)));
    assert!(matches!(decoder.get_frame(), Err(DecodeError::NoFrame)));
    decoder.send_data(&packets[1], Some(-5)).unwrap();
    assert_eq!(decoder.get_frame().unwrap().timestamp, -5);
    // a flush drops the references: the next inter packet shows nothing
    decoder.flush();
    assert!(matches!(decoder.get_frame(), Err(DecodeError::NoFrame)));
    let _ = decoder.send_data(&packets[2], Some(1));
    assert!(decoder.get_frame().is_err(), "no picture after a flush");

    // so does a reset, with the key frame just decoded
    decoder.send_data(&packets[0], Some(2)).unwrap();
    assert_eq!(decoder.get_frame().unwrap().timestamp, 2);
    decoder.reset().unwrap();
    let _ = decoder.send_data(&packets[1], Some(3));
    assert!(decoder.get_frame().is_err(), "no picture after a reset");
    decoder.send_data(&packets[0], Some(4)).unwrap();
    assert_eq!(decoder.get_frame().unwrap().timestamp, 4);
    let all = decoder.decode_all(&packets.concat()).unwrap();
    assert_eq!(all.len(), packets.len());
}

/// Packets sent without reading the pictures out: dav1d takes them until a picture is
/// waiting, then holds the next one (the binding's "Try again", the data is kept). Sending
/// more before the pictures are read is refused with a message, not the binding's panic,
/// and nothing of it is taken; once the pictures are read the same packet goes in, and every
/// picture of the clip comes out once, in order.
#[test]
fn data_sent_while_dav1d_holds_input_is_refused_until_the_pictures_are_read() {
    let packets = clip_packets("av1_aomenc_testsrc2.ivf");
    let mut decoder = Av1Decoder::new().unwrap();
    let mut pictures = Vec::new();
    let mut read = |decoder: &mut Av1Decoder| {
        while let Ok(frame) = decoder.get_frame() {
            pictures.push(frame.timestamp);
        }
    };
    let mut held = None;
    let mut refused = 0;
    for (i, packet) in packets.iter().enumerate() {
        loop {
            match decoder.send_data_owned(packet.clone(), i as i64) {
                Ok(()) => break,
                Err(e) if e.to_string() == "Decode failed: Try again" => {
                    held.get_or_insert(i);
                    break;
                }
                Err(e) => {
                    assert_eq!(
                        e.to_string(),
                        "Decode failed: decoder has unconsumed input; its frames must be \
                         drained first",
                        "packet {i}"
                    );
                    refused += 1;
                    read(&mut decoder);
                }
            }
        }
    }
    loop {
        read(&mut decoder);
        match decoder.decoder.send_pending_data() {
            Ok(()) => break,
            Err(e) => assert!(e.is_again(), "{e}"),
        }
    }
    read(&mut decoder);
    assert!(
        held.is_some(),
        "dav1d should hold a packet when pictures are not read"
    );
    assert!(refused > 0);
    assert_eq!(pictures, (0..packets.len() as i64).collect::<Vec<_>>());
}

#[test]
fn av1_frame_types_map_to_this_crates_three() {
    use bitvue_engine::FrameType as Av1;
    assert_eq!(from_av1_frame_type(Av1::Key), Some(FrameType::Key));
    assert_eq!(from_av1_frame_type(Av1::Inter), Some(FrameType::Inter));
    assert_eq!(from_av1_frame_type(Av1::IntraOnly), Some(FrameType::Intra));
    // a switch frame is predicted from references like an inter frame
    assert_eq!(from_av1_frame_type(Av1::Switch), Some(FrameType::Inter));
    // the rest are not AV1 frame types
    for other in [Av1::BFrame, Av1::SI, Av1::SP, Av1::Unknown] {
        assert_eq!(from_av1_frame_type(other), None, "{other:?}");
    }
}

/// The packets of a clip below `test_data`.
fn clip_packets(name: &str) -> Vec<Vec<u8>> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../test_data")
        .join(name);
    let data = std::fs::read(path).unwrap();
    let (mut pos, mut out) = (32usize, Vec::new());
    while pos + 12 <= data.len() {
        let size = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
        out.push(data[pos + 12..pos + 12 + size].to_vec());
        pos += 12 + size;
    }
    out
}

/// `av1_fuzz_dav1d_frame_thread_hang.ivf` has a packet dav1d refuses (the fourth) among
/// packets it decodes. Once the reference state has diverged from dav1d's, no frame type or
/// quantiser is reported for what follows, although dav1d keeps returning pictures.
#[test]
fn after_a_packet_dav1d_refuses_no_type_or_quantiser_is_reported() {
    let mut decoder = Av1Decoder::new().unwrap();
    let mut refused = false;
    let mut after = 0;
    for (i, packet) in clip_packets("av1_fuzz_dav1d_frame_thread_hang.ivf")
        .into_iter()
        .enumerate()
    {
        let sent = decoder.send_data_owned(packet, i as i64);
        let mut pictures = 0;
        while decoder.get_frame().is_ok() {
            pictures += 1;
        }
        refused |= sent.is_err();
        if refused {
            assert_eq!(
                (decoder.shown_type, decoder.shown_qp),
                (None, None),
                "packet {i}"
            );
            after += pictures;
        }
    }
    assert!(refused, "the clip should hold a refused packet");
    assert!(
        after > 0,
        "dav1d should have kept returning pictures after it"
    );
}

/// After a flush nothing is known about the slots either, whatever dav1d does next.
#[test]
fn a_flush_forgets_the_reference_state() {
    let packets = clip_packets("av1_aomenc_testsrc2.ivf");
    let mut decoder = Av1Decoder::new().unwrap();
    decoder.send_data_owned(packets[0].clone(), 0).unwrap();
    assert_eq!(decoder.shown_type, Some(FrameType::Key));
    decoder.flush();
    assert_eq!((decoder.shown_type, decoder.shown_qp), (None, None));
    // an inter packet right after the flush: its picture type is not trusted ...
    let _ = decoder.send_data_owned(packets[3].clone(), 1);
    assert_eq!(decoder.shown_type, None);
    // ... until a key frame starts the state afresh
    decoder.send_data_owned(packets[0].clone(), 2).unwrap();
    assert_eq!(decoder.shown_type, Some(FrameType::Key));
    assert_eq!(decoder.shown_qp, Some(14));
}

// ---- the end-of-stream drain (#823) ------------------------------------------------------

/// A scripted decoder for `drain_frames`: hands out `script` in order, then panics, so a
/// drain that asks once more after its stop is caught; counts the calls.
struct Script {
    steps: std::collections::VecDeque<Result<DecodedFrame>>,
    calls: usize,
}

impl Script {
    fn new(steps: Vec<Result<DecodedFrame>>) -> Self {
        Self {
            steps: steps.into(),
            calls: 0,
        }
    }

    fn next(&mut self) -> Result<DecodedFrame> {
        self.calls += 1;
        self.steps
            .pop_front()
            .expect("the drain asked past the end of its script")
    }
}

/// A 1x1 monochrome picture told apart by its timestamp.
fn picture(timestamp: i64) -> DecodedFrame {
    DecodedFrame {
        width: 1,
        height: 1,
        bit_depth: 8,
        y_plane: vec![0u8].into(),
        y_stride: 1,
        u_plane: None,
        u_stride: 0,
        v_plane: None,
        v_stride: 0,
        timestamp,
        frame_type: None,
        qp_avg: None,
        chroma_format: ChromaFormat::Monochrome,
    }
}

fn drain(script: &mut Script, out: &mut Vec<DecodedFrame>) -> Result<()> {
    drain_frames(|| script.next(), out)
}

fn timestamps(frames: &[DecodedFrame]) -> Vec<i64> {
    frames.iter().map(|f| f.timestamp).collect()
}

/// `NoFrame` is the end: the drain stops at the first one, keeps every picture before it
/// and asks nothing more (dav1d's EAGAIN after the last picture; it used to keep asking,
/// 100 times on every clean stream).
#[test]
fn the_drain_ends_at_the_first_no_frame() {
    for pictures in [0usize, 1, 2, 99, 100, 150] {
        let mut steps: Vec<_> = (0..pictures as i64).map(|t| Ok(picture(t))).collect();
        steps.push(Err(DecodeError::NoFrame));
        // a picture after the end must not be taken
        steps.push(Ok(picture(-1)));
        let mut script = Script::new(steps);
        let mut out = vec![picture(-7)]; // what the caller already holds stays first
        drain(&mut script, &mut out).unwrap();
        let mut expected = vec![-7];
        expected.extend(0..pictures as i64);
        assert_eq!(timestamps(&out), expected, "{pictures} pictures");
        assert_eq!(script.calls, pictures + 1, "{pictures} pictures");
    }
}

/// Any other error is the drain's result, with its cause: the pictures before it stay in
/// the output, nothing after it is asked for. Every error kind, at the start, in the middle
/// and after many pictures.
#[test]
fn any_other_error_ends_the_drain_with_its_cause() {
    let errors = || {
        [
            DecodeError::Decode("Invalid argument".to_string()),
            DecodeError::Init("gone".to_string()),
            DecodeError::UnsupportedFormat,
        ]
    };
    for before in [0usize, 1, 3, 120] {
        for error in errors() {
            let expected_message = error.to_string();
            let mut steps: Vec<_> = (0..before as i64).map(|t| Ok(picture(t))).collect();
            steps.push(Err(error));
            steps.push(Ok(picture(-1)));
            steps.push(Err(DecodeError::NoFrame));
            let mut script = Script::new(steps);
            let mut out = Vec::new();
            let result = drain(&mut script, &mut out);
            let case = format!("{expected_message} after {before}");
            assert_eq!(
                result.map_err(|e| e.to_string()),
                Err(expected_message.clone()),
                "{case}"
            );
            assert_eq!(
                timestamps(&out),
                (0..before as i64).collect::<Vec<_>>(),
                "{case}"
            );
            assert_eq!(script.calls, before + 1, "{case}");
        }
    }
}

proptest::proptest! {
    /// Model: a script of `n` pictures and then one stop (`NoFrame` or an error) drains to
    /// exactly those `n` pictures, in order, with `Ok` for `NoFrame` and the error
    /// otherwise, in `n + 1` calls.
    #[test]
    fn the_drain_follows_its_model(n in 0usize..300, stop in 0u8..4) {
        let stop_with = |k: u8| match k {
            0 => DecodeError::NoFrame,
            1 => DecodeError::Decode("bad tile".to_string()),
            2 => DecodeError::UnsupportedFormat,
            _ => DecodeError::Init("x".to_string()),
        };
        let mut steps: Vec<_> = (0..n as i64).map(|t| Ok(picture(t))).collect();
        steps.push(Err(stop_with(stop)));
        let mut script = Script::new(steps);
        let mut out = Vec::new();
        let result = drain(&mut script, &mut out);
        proptest::prop_assert_eq!(timestamps(&out), (0..n as i64).collect::<Vec<_>>());
        proptest::prop_assert_eq!(script.calls, n + 1);
        match stop {
            0 => proptest::prop_assert!(result.is_ok()),
            k => proptest::prop_assert_eq!(
                result.map_err(|e| e.to_string()),
                Err(stop_with(k).to_string())
            ),
        }
    }
}

/// The real decoder: a clean clip drains to `Ok` with every picture not read yet, and a
/// second drain finds nothing more and is `Ok` too (EAGAIN only, nothing invented).
#[test]
fn dav1d_drains_a_clean_clip_to_ok_and_then_to_nothing() {
    let packets = clip_packets("av1_aomenc_testsrc2.ivf");
    for read_while_sending in [true, false] {
        let mut decoder = Av1Decoder::new().unwrap();
        let mut frames = Vec::new();
        let mut sent = 0;
        for (i, packet) in packets.iter().enumerate() {
            // without reading, dav1d holds the next packet back: stop sending there
            if decoder.send_data(packet, i as i64).is_err() {
                break;
            }
            sent += 1;
            if read_while_sending {
                while let Ok(frame) = decoder.get_frame() {
                    frames.push(frame);
                }
            }
        }
        decoder.drain_decoder_frames(&mut frames).unwrap();
        if read_while_sending {
            assert_eq!(frames.len(), 12);
        } else {
            assert!(
                !frames.is_empty() && frames.len() <= sent,
                "{}",
                frames.len()
            );
        }
        let held = frames.len();
        decoder.drain_decoder_frames(&mut frames).unwrap();
        assert_eq!(
            frames.len(),
            held,
            "read_while_sending {read_while_sending}"
        );
    }
}

// ---- the packet loop of a whole-stream decode (#843) -------------------------------------

/// One step of what a scripted decoder hands out after a packet.
#[derive(Debug, Clone, Copy)]
enum Step {
    /// A picture (numbered across the stream).
    Picture,
    /// `NoFrame`: this packet's pictures are done.
    Done,
    /// An error (`error_of`).
    Fail(u8),
}

fn error_of(kind: u8) -> DecodeError {
    match kind % 3 {
        0 => DecodeError::Decode("Invalid argument".to_string()),
        1 => DecodeError::UnsupportedFormat,
        _ => DecodeError::Init("lost".to_string()),
    }
}

/// A scripted packet: whether `send_packet` refuses it, and the steps it queues. Steps
/// queued after a `Done` are read later: by the next packet's loop, or by the end-of-stream
/// drain after the last packet.
#[derive(Debug, Clone)]
struct Scripted {
    refused: bool,
    steps: Vec<Step>,
}

struct FakeDecoder {
    script: std::collections::VecDeque<Scripted>,
    queued: std::collections::VecDeque<Step>,
    pictures: i64,
    sent: Vec<(Vec<u8>, i64)>,
}

impl FakeDecoder {
    fn new(packets: &[Scripted]) -> Self {
        Self {
            script: packets.iter().cloned().collect(),
            queued: Default::default(),
            pictures: 0,
            sent: Vec::new(),
        }
    }
}

impl PacketDecoder for FakeDecoder {
    fn send_packet(&mut self, data: Vec<u8>, timestamp: i64) -> Result<()> {
        self.sent.push((data, timestamp));
        let packet = self.script.pop_front().expect("more packets than scripted");
        self.queued.extend(packet.steps);
        if packet.refused {
            Err(DecodeError::Decode("refused".to_string()))
        } else {
            Ok(())
        }
    }

    fn next_frame(&mut self) -> Result<DecodedFrame> {
        match self.queued.pop_front() {
            Some(Step::Picture) => {
                self.pictures += 1;
                Ok(picture(self.pictures - 1))
            }
            Some(Step::Fail(kind)) => Err(error_of(kind)),
            Some(Step::Done) | None => Err(DecodeError::NoFrame),
        }
    }
}

/// Packets `0..n` with data `[i]` and timestamp `100 + i`.
fn stream(n: usize) -> impl Iterator<Item = Result<(Vec<u8>, i64)>> {
    (0..n).map(|i| Ok((vec![i as u8], 100 + i as i64)))
}

fn ok(pictures: usize) -> Scripted {
    let mut steps = vec![Step::Picture; pictures];
    steps.push(Step::Done);
    Scripted {
        refused: false,
        steps,
    }
}

/// (packet, timestamp, message) of each failure.
fn failures(report: &DecodeReport) -> Vec<(Option<usize>, Option<i64>, String)> {
    report
        .failures
        .iter()
        .map(|f| (f.packet, f.timestamp, f.error.to_string()))
        .collect()
}

/// A refused packet at the start, in the middle and at the end: it is a failure of that
/// packet, the pictures of every other packet (before and after) are kept, and decoding
/// goes on. The packets reach the decoder in order with their timestamps.
#[test]
fn a_refused_packet_is_reported_and_the_others_still_decode() {
    for bad in [0usize, 2, 4] {
        let mut packets: Vec<_> = (0..5).map(|_| ok(1)).collect();
        packets[bad] = Scripted {
            refused: true,
            steps: vec![Step::Done],
        };
        let mut decoder = FakeDecoder::new(&packets);
        let report = decode_packets(&mut decoder, stream(5)).unwrap();
        assert_eq!(timestamps(&report.frames), vec![0, 1, 2, 3], "bad {bad}");
        assert_eq!(
            failures(&report),
            vec![(
                Some(bad),
                Some(100 + bad as i64),
                "Decode failed: refused".to_string()
            )],
            "bad {bad}"
        );
        let sent: Vec<_> = stream(5).map(|p| p.unwrap()).collect();
        assert_eq!(decoder.sent, sent);
    }
}

/// A refused packet whose earlier pictures are still waiting (dav1d's EAGAIN): they are
/// read out after the refusal, not lost.
#[test]
fn pictures_waiting_behind_a_refused_send_are_still_read() {
    let packets = [
        ok(1),
        Scripted {
            refused: true,
            steps: vec![Step::Picture, Step::Picture, Step::Done],
        },
        ok(1),
    ];
    let report = decode_packets(&mut FakeDecoder::new(&packets), stream(3)).unwrap();
    assert_eq!(timestamps(&report.frames), vec![0, 1, 2, 3]);
    assert_eq!(report.failures.len(), 1);
    assert_eq!(report.failures[0].packet, Some(1));
}

/// A picture error at the start, in the middle and at the end of the stream, of every kind:
/// the pictures before it are kept, the error is that packet's with its cause, the packets
/// after it still decode, and what the decoder hands out after the error is read by the
/// next packet rather than lost.
#[test]
fn a_picture_error_is_reported_against_its_packet() {
    for bad in [0usize, 2, 4] {
        for kind in 0..3u8 {
            let mut packets: Vec<_> = (0..5).map(|_| ok(1)).collect();
            packets[bad] = Scripted {
                refused: false,
                steps: vec![Step::Picture, Step::Fail(kind), Step::Picture, Step::Done],
            };
            let report = decode_packets(&mut FakeDecoder::new(&packets), stream(5)).unwrap();
            let case = format!("bad {bad} kind {kind}");
            // the picture after the error comes out with the next read: 6 in all
            assert_eq!(
                timestamps(&report.frames),
                (0..6).collect::<Vec<_>>(),
                "{case}"
            );
            assert_eq!(
                failures(&report),
                vec![(
                    Some(bad),
                    Some(100 + bad as i64),
                    error_of(kind).to_string()
                )],
                "{case}"
            );
        }
    }
}

/// The end-of-stream drain: its pictures are kept and its error is a failure with no packet.
#[test]
fn the_end_of_stream_drain_is_part_of_the_report() {
    let packets = [Scripted {
        refused: false,
        steps: vec![Step::Picture, Step::Done, Step::Picture, Step::Fail(0)],
    }];
    let report = decode_packets(&mut FakeDecoder::new(&packets), stream(1)).unwrap();
    assert_eq!(timestamps(&report.frames), vec![0, 1]);
    assert_eq!(
        failures(&report),
        vec![(None, None, error_of(0).to_string())]
    );
    // no packets at all: the drain alone
    let report = decode_packets(&mut FakeDecoder::new(&[]), stream(0)).unwrap();
    assert!(report.frames.is_empty() && report.failures.is_empty());
}

/// A packet the container cannot give (a cut file) is the error of the whole call, after
/// the packets before it were sent; nothing after it is asked for.
#[test]
fn a_broken_container_ends_the_decode() {
    let packets = [ok(1), ok(1)];
    let mut decoder = FakeDecoder::new(&packets);
    let cut = stream(1).chain(std::iter::once(Err(DecodeError::Decode(
        "Incomplete frame data".to_string(),
    ))));
    let err = decode_packets(&mut decoder, cut).unwrap_err();
    assert_eq!(err.to_string(), "Decode failed: Incomplete frame data");
    assert_eq!(decoder.sent.len(), 1);
}

/// `into_frames`: all pictures when nothing failed; the first failure, named by packet and
/// timestamp (or as the drain), with the counts, when something did; an error for no
/// picture at all.
#[test]
fn into_frames_is_all_or_the_first_failure() {
    let frames = || vec![picture(0), picture(1)];
    let failure = |packet: Option<usize>, ts: Option<i64>, kind| PacketFailure {
        packet,
        timestamp: ts,
        error: error_of(kind),
    };
    let clean = DecodeReport {
        frames: frames(),
        failures: vec![],
    };
    assert_eq!(timestamps(&clean.into_frames().unwrap()), vec![0, 1]);
    let failed = DecodeReport {
        frames: frames(),
        failures: vec![failure(Some(3), Some(7), 0), failure(None, None, 1)],
    };
    assert_eq!(
        failed.into_frames().unwrap_err().to_string(),
        "Decode failed: packet 3 (ts=7): Decode failed: Invalid argument \
         (2 frame(s) decoded, 2 failure(s))"
    );
    let drain = DecodeReport {
        frames: vec![],
        failures: vec![failure(None, None, 1)],
    };
    assert_eq!(
        drain.into_frames().unwrap_err().to_string(),
        "Decode failed: end-of-stream drain: Unsupported pixel format \
         (0 frame(s) decoded, 1 failure(s))"
    );
    assert_eq!(
        DecodeReport::default()
            .into_frames()
            .unwrap_err()
            .to_string(),
        "Decode failed: Failed to decode any frames"
    );
}

proptest::proptest! {
    /// Model: for any script of packets (refused or not, 0-3 pictures, ended by `NoFrame` or
    /// an error), the report holds every scripted picture in order and one failure per
    /// refusal and per error, in packet order (a refusal before its packet's error).
    #[test]
    fn the_packet_loop_follows_its_model(
        script in proptest::collection::vec(
            (proptest::bool::weighted(0.2), 0usize..4, proptest::option::weighted(0.3, 0u8..3)),
            0..40,
        )
    ) {
        let packets: Vec<Scripted> = script
            .iter()
            .map(|&(refused, pictures, error)| {
                let mut steps = vec![Step::Picture; pictures];
                steps.push(error.map_or(Step::Done, Step::Fail));
                Scripted { refused, steps }
            })
            .collect();
        let report =
            decode_packets(&mut FakeDecoder::new(&packets), stream(packets.len())).unwrap();
        let total: usize = script.iter().map(|s| s.1).sum();
        proptest::prop_assert_eq!(timestamps(&report.frames), (0..total as i64).collect::<Vec<_>>());
        let mut expected = Vec::new();
        for (i, &(refused, _, error)) in script.iter().enumerate() {
            let at = (Some(i), Some(100 + i as i64));
            if refused {
                expected.push((at.0, at.1, "Decode failed: refused".to_string()));
            }
            if let Some(kind) = error {
                expected.push((at.0, at.1, error_of(kind).to_string()));
            }
        }
        proptest::prop_assert_eq!(failures(&report), expected);
    }
}

/// Every dav1d layout to its own format (#842): the label is not guessed from plane sizes.
#[test]
fn each_dav1d_layout_is_its_own_chroma_format() {
    use dav1d::PixelLayout as L;
    let pairs = [
        (L::I400, ChromaFormat::Monochrome),
        (L::I420, ChromaFormat::Yuv420),
        (L::I422, ChromaFormat::Yuv422),
        (L::I444, ChromaFormat::Yuv444),
    ];
    for (layout, format) in pairs {
        assert_eq!(chroma_format_of(layout), format, "{layout:?}");
    }
}

// ---- the raw OBU path of `decode_all` (#847) ----------------------------------------------

/// The raw stream is one packet: its pictures up to `NoFrame`, then the end-of-stream drain.
/// A refusal or a picture error of any kind, at the start, in the middle or in the drain, is
/// the error, naming the packet and its cause; it used to be `Ok` with the pictures before
/// it (`Err(Decode) => break`). The data reaches the decoder once, with timestamp 0.
#[test]
fn a_raw_stream_reports_any_error_but_no_frame() {
    let raw = |steps: Vec<Step>, refused| {
        let mut decoder = FakeDecoder::new(&[Scripted { refused, steps }]);
        let result = decode_raw(&mut decoder, vec![7, 8]).map(|f| timestamps(&f));
        assert_eq!(decoder.sent, vec![(vec![7, 8], 0)]);
        result.map_err(|e| e.to_string())
    };
    use Step::{Done, Fail, Picture};
    assert_eq!(raw(vec![Picture, Picture, Done], false), Ok(vec![0, 1]));
    // pictures past the first `NoFrame` come out in the end-of-stream drain
    assert_eq!(
        raw(vec![Picture, Done, Picture, Done], false),
        Ok(vec![0, 1])
    );
    for kind in 0..3u8 {
        let cause = error_of(kind).to_string();
        for before in [0usize, 1, 3] {
            let mut steps = vec![Picture; before];
            steps.extend([Fail(kind), Picture, Done]);
            assert_eq!(
                raw(steps, false),
                Err(format!(
                    "Decode failed: packet 0 (ts=0): {cause} ({} frame(s) decoded, 1 failure(s))",
                    before + 1
                )),
                "kind {kind} before {before}"
            );
        }
        // in the end-of-stream drain
        assert_eq!(
            raw(vec![Picture, Done, Fail(kind)], false),
            Err(format!(
                "Decode failed: end-of-stream drain: {cause} (1 frame(s) decoded, 1 failure(s))"
            ))
        );
    }
    assert_eq!(
        raw(vec![Picture, Done], true),
        Err("Decode failed: packet 0 (ts=0): Decode failed: refused \
             (1 frame(s) decoded, 1 failure(s))"
            .to_string())
    );
    assert_eq!(
        raw(vec![Done], false),
        Err("Decode failed: Failed to decode any frames".to_string())
    );
}

proptest::proptest! {
    /// Model: a raw stream (refused or not) whose pictures are interleaved with `NoFrame`s
    /// and errors is `Ok` with every picture exactly when nothing was refused, no error
    /// came up before the second `NoFrame` (the end of the drain) and a picture came out;
    /// otherwise it is the first failure as the error.
    #[test]
    fn the_raw_path_follows_its_model(
        refused in proptest::bool::weighted(0.2),
        steps in proptest::collection::vec(0u8..6, 0..30),
    ) {
        let steps: Vec<Step> = steps
            .iter()
            .map(|&k| match k {
                0..=2 => Step::Picture,
                3 => Step::Done,
                k => Step::Fail(k),
            })
            .collect();
        let mut decoder = FakeDecoder::new(&[Scripted { refused, steps: steps.clone() }]);
        let result = decode_raw(&mut decoder, vec![1]);
        // the model: the packet's drain, then the end-of-stream drain, each up to its stop
        let mut queue = steps.iter();
        let (mut pictures, mut errors) = (0usize, Vec::new());
        if refused {
            errors.push("Decode failed: refused".to_string());
        }
        for _drain in 0..2 {
            for step in queue.by_ref() {
                match step {
                    Step::Picture => pictures += 1,
                    Step::Done => break,
                    Step::Fail(k) => {
                        errors.push(error_of(*k).to_string());
                        break;
                    }
                }
            }
        }
        match result {
            Ok(frames) => {
                proptest::prop_assert!(errors.is_empty() && pictures > 0);
                proptest::prop_assert_eq!(timestamps(&frames), (0..pictures as i64).collect::<Vec<_>>());
            }
            Err(e) => {
                let e = e.to_string();
                match errors.first() {
                    Some(first) => proptest::prop_assert!(e.contains(first.as_str()), "{} vs {}", e, first),
                    None => proptest::prop_assert_eq!(pictures, 0),
                }
            }
        }
    }
}

/// The real decoder (dav1d) on a raw OBU stream (the clip's packets back to back): clean, it
/// is the same pictures as the IVF clip; with packet `k` garbled, it is an error naming the
/// cause, not `Ok` with the `k` pictures before it as it used to be.
#[test]
fn dav1d_reports_a_corrupt_raw_obu_stream() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../test_data/av1_aomenc_testsrc2.ivf");
    let ivf_frames = Av1Decoder::new()
        .unwrap()
        .decode_all(&std::fs::read(path).unwrap())
        .unwrap();
    let packets = clip_packets("av1_aomenc_testsrc2.ivf");
    let raw_frames = Av1Decoder::new()
        .unwrap()
        .decode_all(&packets.concat())
        .unwrap();
    assert_eq!(raw_frames.len(), ivf_frames.len());
    for (raw, ivf) in raw_frames.iter().zip(&ivf_frames) {
        assert_eq!(raw.y_plane, ivf.y_plane);
    }
    for k in [0usize, 1, 3, 11] {
        let mut data = packets[..=k].concat();
        let start = data.len() - packets[k].len();
        for b in data[start..].iter_mut().skip(4).step_by(3) {
            *b ^= 0xA5;
        }
        let err = Av1Decoder::new().unwrap().decode_all(&data).unwrap_err();
        assert!(
            err.to_string()
                .starts_with("Decode failed: packet 0 (ts=0): "),
            "packet {k}: {err}"
        );
    }
}

/// The real decoder (dav1d): packet 3 of a clean clip garbled so dav1d refuses it. The
/// report names packet 3, keeps the three pictures before it byte for byte, and goes on
/// with the packets after it; `decode_all` is that failure as its error (it used to be `Ok`
/// with the pictures that happened to decode). The streaming file path does the same.
#[test]
fn dav1d_reports_a_corrupt_packet_and_keeps_the_pictures_before_it() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../test_data/av1_aomenc_testsrc2.ivf");
    let clean = std::fs::read(path).unwrap();
    let clean_frames = Av1Decoder::new().unwrap().decode_all(&clean).unwrap();
    assert_eq!(clean_frames.len(), 12);
    // packet 3's payload: after the 32-byte file header and three 12-byte packet headers
    let packets = clip_packets("av1_aomenc_testsrc2.ivf");
    let start = 32 + packets[..3].iter().map(|p| 12 + p.len()).sum::<usize>() + 12;
    let mut corrupt = clean.clone();
    for b in corrupt[start..start + packets[3].len()]
        .iter_mut()
        .skip(4)
        .step_by(3)
    {
        *b ^= 0xA5;
    }

    let from_memory = Av1Decoder::new()
        .unwrap()
        .decode_ivf_report(&corrupt)
        .unwrap();
    let from_reader = Av1Decoder::new()
        .unwrap()
        .decode_ivf_streaming(
            &mut std::io::BufReader::new(std::io::Cursor::new(corrupt.clone())),
            corrupt[..32].try_into().unwrap(),
        )
        .unwrap();
    for report in [&from_memory, &from_reader] {
        assert_eq!(report.failures[0].packet, Some(3), "{:?}", failures(report));
        assert!(report.frames.len() >= 3);
        for (got, want) in report.frames[..3].iter().zip(&clean_frames) {
            assert_eq!(got.y_plane, want.y_plane);
            assert_eq!(got.u_plane, want.u_plane);
        }
    }
    assert_eq!(failures(&from_memory), failures(&from_reader));
    assert_eq!(from_memory.frames.len(), from_reader.frames.len());

    let err = Av1Decoder::new().unwrap().decode_all(&corrupt).unwrap_err();
    assert!(err.to_string().contains("packet 3 (ts="), "{err}");
}

/// Takes any packet: an empty one is refused, any other gives one picture with its
/// timestamp. Records what it was sent.
#[derive(Default)]
struct Echo {
    sent: Vec<(Vec<u8>, i64)>,
    waiting: Option<i64>,
}

impl PacketDecoder for Echo {
    fn send_packet(&mut self, data: Vec<u8>, timestamp: i64) -> Result<()> {
        let empty = data.is_empty();
        self.sent.push((data, timestamp));
        if empty {
            return Err(DecodeError::Decode("empty packet".to_string()));
        }
        self.waiting = Some(timestamp);
        Ok(())
    }

    fn next_frame(&mut self) -> Result<DecodedFrame> {
        self.waiting.take().map(picture).ok_or(DecodeError::NoFrame)
    }
}

/// One byte per read.
struct OneByte<'a>(&'a [u8]);

impl std::io::Read for OneByte<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let Some((&first, rest)) = self.0.split_first() else {
            return Ok(0);
        };
        if buf.is_empty() {
            return Ok(0);
        }
        buf[0] = first;
        self.0 = rest;
        Ok(1)
    }
}

/// An IVF file of `payloads`, packet `i` at timestamp `i + 10`.
fn ivf_of(payloads: &[&[u8]]) -> Vec<u8> {
    let mut data = b"DKIF\0\0\x20\0AV01".to_vec();
    data.resize(32, 0);
    for (i, p) in payloads.iter().enumerate() {
        data.extend((p.len() as u32).to_le_bytes());
        data.extend((i as u64 + 10).to_le_bytes());
        data.extend(*p);
    }
    data
}

fn echo_report<R: std::io::Read>(reader: R) -> (Result<DecodeReport>, Vec<(Vec<u8>, i64)>) {
    let mut echo = Echo::default();
    let report = decode_ivf_packets(&mut echo, IvfPacketReader::new(reader, 32));
    (report, echo.sent)
}

/// #939: the IVF decode reads the same packets and reports the same cut whether the bytes
/// come whole or one per read, at every cut of a file with empty packets in it. An empty
/// packet is sent (and refused by this decoder) like any other, it no longer ends the stream
/// in silence.
#[test]
fn the_ivf_decode_does_not_depend_on_how_the_reads_are_split() {
    let whole = ivf_of(&[b"ab", b"", b"cdefg", b"", b"h"]);
    for len in 32..=whole.len() {
        let (slice, slice_sent) = echo_report(&whole[32..len]);
        let (bytes, bytes_sent) = echo_report(OneByte(&whole[32..len]));
        let (slice, bytes) = (slice.unwrap(), bytes.unwrap());
        assert_eq!(failures(&slice), failures(&bytes), "len {len}");
        assert_eq!(timestamps(&slice.frames), timestamps(&bytes.frames));
        assert_eq!(slice_sent, bytes_sent, "len {len}");
    }
    let (report, sent) = echo_report(OneByte(&whole[32..]));
    let report = report.unwrap();
    assert_eq!(
        sent.iter().map(|(d, t)| (d.len(), *t)).collect::<Vec<_>>(),
        [(2, 10), (0, 11), (5, 12), (0, 13), (1, 14)]
    );
    assert_eq!(timestamps(&report.frames), [10, 12, 14]);
    assert_eq!(
        failures(&report),
        [
            (Some(1), Some(11), "Decode failed: empty packet".to_string()),
            (Some(3), Some(13), "Decode failed: empty packet".to_string()),
        ]
    );
    // Cut 3 bytes into packet 2's payload: packets 0 and 1 are sent, the cut is a failure
    // at packet 2 with no timestamp, before nothing else.
    let len = 32 + 12 + 2 + 12 + 12 + 3;
    let (report, sent) = echo_report(OneByte(&whole[32..len]));
    assert_eq!(sent.len(), 2);
    assert_eq!(
        failures(&report.unwrap())[1],
        (
            Some(2),
            None,
            "Decode failed: IVF packet 2 at byte 58: 3 of 5 payload bytes, packet dropped"
                .to_string()
        )
    );
}

/// A timestamp past `i64::MAX` and a read error are the error of the whole call, after the
/// packets before them were sent.
#[test]
fn a_bad_timestamp_or_a_read_error_ends_the_ivf_decode() {
    let mut data = ivf_of(&[b"a", b"b"]);
    data[32 + 12 + 1 + 4..32 + 12 + 1 + 12].copy_from_slice(&u64::MAX.to_le_bytes());
    let (report, sent) = echo_report(OneByte(&data[32..]));
    assert_eq!(
        report.unwrap_err().to_string(),
        "Decode failed: IVF frame timestamp is out of valid range"
    );
    assert_eq!(sent.len(), 1);

    struct Broken;
    impl std::io::Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("disk on fire"))
        }
    }
    let data = ivf_of(&[b"a"]);
    let (report, sent) = echo_report(std::io::Read::chain(&data[32..], Broken));
    assert_eq!(
        report.unwrap_err().to_string(),
        "Decode failed: Failed to read IVF packet: disk on fire"
    );
    assert_eq!(sent.len(), 1);
}

/// A cut is reported in stream order: after the packets' failures, before the
/// end-of-stream drain's.
#[test]
fn an_ivf_cut_comes_before_the_drain_failure() {
    let script = [Scripted {
        refused: false,
        steps: vec![Step::Done, Step::Picture, Step::Fail(0)],
    }];
    let mut data = ivf_of(&[b"a"]);
    data.extend([9, 0, 0]);
    let mut decoder = FakeDecoder::new(&script);
    let report = decode_ivf_packets(&mut decoder, IvfPacketReader::new(&data[32..], 32)).unwrap();
    assert_eq!(timestamps(&report.frames), [0]);
    assert_eq!(
        failures(&report),
        [
            (
                Some(1),
                None,
                "Decode failed: IVF packet 1 at byte 45: 3 of the 12 header bytes, packet \
                 dropped"
                    .to_string()
            ),
            (None, None, error_of(0).to_string()),
        ]
    );
}

/// `MAX_FRAMES_PER_FILE` packets decode; one more is the error of the whole call.
#[test]
fn more_than_the_packet_limit_ends_the_ivf_decode() {
    let mut data = Vec::with_capacity(12 * (MAX_FRAMES_PER_FILE + 1));
    for ts in 0..=MAX_FRAMES_PER_FILE as u64 {
        data.extend([1, 0, 0, 0]);
        data.extend(ts.to_le_bytes());
        data.push(0xAA);
    }
    let at_limit = 13 * MAX_FRAMES_PER_FILE;
    let (report, sent) = echo_report(&data[..at_limit]);
    assert_eq!(report.unwrap().frames.len(), MAX_FRAMES_PER_FILE);
    assert_eq!(sent.len(), MAX_FRAMES_PER_FILE);
    let (report, sent) = echo_report(&data[..]);
    assert_eq!(
        report.unwrap_err().to_string(),
        "Decode failed: IVF file contains too many frames"
    );
    assert_eq!(sent.len(), MAX_FRAMES_PER_FILE);
}

/// The report path reads the packets from the header's `header_size` on, as the streaming
/// path does after seeking there: 4 bytes of header extension before the key frame packet.
#[test]
fn both_ivf_paths_start_at_the_header_size() {
    let key = &clip_packets("av1_aomenc_testsrc2.ivf")[0];
    let mut data = ivf_of(&[key]);
    data[6] = 36;
    data.splice(32..32, [0xEE; 4]);
    let from_bytes = Av1Decoder::new().unwrap().decode_ivf_report(&data).unwrap();
    let from_reader = Av1Decoder::new()
        .unwrap()
        .decode_ivf_streaming(
            &mut std::io::BufReader::with_capacity(5, std::io::Cursor::new(data.clone())),
            data[..32].try_into().unwrap(),
        )
        .unwrap();
    for report in [&from_bytes, &from_reader] {
        assert!(report.failures.is_empty(), "{:?}", failures(report));
        assert_eq!(timestamps(&report.frames), [10]);
    }
    assert_eq!(from_bytes.frames[0].y_plane, from_reader.frames[0].y_plane);
}
