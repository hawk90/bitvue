//! Index extractor: truncated input, I/O error injection, limits and callbacks (#574).

use crate::{Av1IndexExtractor, BitvueError, ExtractorFactory, H264IndexExtractor, IndexExtractor};
use proptest::prelude::*;
use std::cell::{Cell, RefCell};
use std::io::{self, Cursor, Read, Seek, SeekFrom};

// AV1 OBU types used below.
const SEQ: u8 = 1;
const TD: u8 = 2;
const FRAME_HEADER: u8 = 3;
const METADATA: u8 = 5;
const FRAME: u8 = 6;

/// An OBU with a size field and `payload` bytes of 0xAA.
fn obu(obu_type: u8, payload: usize) -> Vec<u8> {
    let mut out = vec![(obu_type << 3) | 0x02];
    let mut size = payload as u64;
    loop {
        let byte = (size & 0x7F) as u8;
        size >>= 7;
        if size == 0 {
            out.push(byte);
            break;
        }
        out.push(byte | 0x80);
    }
    out.extend(std::iter::repeat_n(0xAA, payload));
    out
}

fn concat(parts: &[Vec<u8>]) -> Vec<u8> {
    parts.concat()
}

/// Byte offsets where each part starts.
fn offsets(parts: &[Vec<u8>]) -> Vec<u64> {
    parts
        .iter()
        .scan(0u64, |at, p| {
            let start = *at;
            *at += p.len() as u64;
            Some(start)
        })
        .collect()
}

fn h264_nal(unit_type: u8, payload: usize) -> Vec<u8> {
    let mut out = vec![0, 0, 0, 1, 0x60 | unit_type];
    out.extend(std::iter::repeat_n(0xAB, payload));
    out
}

/// A reader that fails every read once the position reaches `fail_at` (not an EOF error).
struct FailingReader {
    inner: Cursor<Vec<u8>>,
    fail_at: u64,
}

impl Read for FailingReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.inner.position() >= self.fail_at {
            return Err(io::Error::other("injected read failure"));
        }
        let room = (self.fail_at - self.inner.position()) as usize;
        let n = buf.len().min(room);
        self.inner.read(&mut buf[..n])
    }
}

impl Seek for FailingReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.inner.seek(pos)
    }
}

fn full(extractor: &dyn IndexExtractor, data: Vec<u8>) -> Result<Vec<u64>, BitvueError> {
    extractor
        .extract_full_index(&mut Cursor::new(data), None, None)
        .map(|frames| frames.iter().map(|f| f.byte_offset).collect())
}

// ---------------------------------------------------------------------------
// AV1 quick index
// ---------------------------------------------------------------------------

#[test]
fn av1_quick_skips_non_key_obus_with_a_payload() {
    let parts = [
        obu(METADATA, 3),
        obu(FRAME_HEADER, 4),
        obu(SEQ, 2),
        obu(FRAME, 5),
    ];
    let at = offsets(&parts);
    let qi = Av1IndexExtractor::new()
        .extract_quick_index(&mut Cursor::new(concat(&parts)))
        .unwrap();
    let got: Vec<_> = qi
        .seek_points
        .iter()
        .map(|s| (s.display_idx, s.byte_offset))
        .collect();
    // The frame header OBU is not a seek point and does not take a display index in quick mode.
    assert_eq!(got, vec![(0, at[2]), (1, at[3])]);
    assert!(qi.seek_points.iter().all(|s| s.is_keyframe));
}

#[test]
fn av1_quick_stops_after_five_seek_points() {
    let parts: Vec<_> = (0..7).map(|_| obu(FRAME, 2)).collect();
    let data = concat(&parts);
    let len = data.len() as u64;
    let qi = Av1IndexExtractor::new()
        .extract_quick_index(&mut Cursor::new(data))
        .unwrap();
    assert_eq!(qi.seek_points.len(), 5);
    assert_eq!(qi.seek_points[4].byte_offset, offsets(&parts)[4]);
    assert_eq!(qi.file_size, len);
    // file_size / (file_size / 5) with integer division.
    assert_eq!(qi.estimated_frame_count, Some((len / (len / 5)) as usize));
}

#[test]
fn av1_quick_single_seek_point_has_no_estimate() {
    let qi = Av1IndexExtractor::new()
        .extract_quick_index(&mut Cursor::new(obu(SEQ, 3)))
        .unwrap();
    assert_eq!(qi.seek_points.len(), 1);
    assert_eq!(qi.estimated_frame_count, None);
}

#[test]
fn av1_quick_zero_size_obu_does_not_end_the_scan() {
    // #875: an OBU with an explicit size of 0 is skipped like any other.
    let data = concat(&[obu(SEQ, 0), obu(FRAME, 3)]);
    let qi = Av1IndexExtractor::new()
        .extract_quick_index(&mut Cursor::new(data))
        .unwrap();
    let got: Vec<u64> = qi.seek_points.iter().map(|s| s.byte_offset).collect();
    assert_eq!(got, vec![0, 2]);
}

#[test]
fn av1_quick_stream_starting_with_a_temporal_delimiter() {
    // #875 repro: TD (size 0), sequence header (size 2), frame (size 3).
    let data = vec![0x12, 0x00, 0x0A, 0x02, 0, 0, 0x32, 0x03, 1, 2, 3];
    let qi = Av1IndexExtractor::new()
        .extract_quick_index(&mut Cursor::new(data))
        .unwrap();
    let got: Vec<u64> = qi.seek_points.iter().map(|s| s.byte_offset).collect();
    assert_eq!(got, vec![2, 6]);
}

#[test]
fn av1_quick_truncated_size_field_is_an_error() {
    // Header says a size follows, then the data ends.
    let err = Av1IndexExtractor::new()
        .extract_quick_index(&mut Cursor::new(vec![(FRAME << 3) | 0x02]))
        .unwrap_err();
    assert!(matches!(err, BitvueError::Io(_)), "{err:?}");
}

#[test]
fn av1_quick_overlong_size_field_is_a_parse_error() {
    let mut data = vec![(FRAME << 3) | 0x02];
    data.extend([0x80; 9]);
    data.push(0x01);
    let err = Av1IndexExtractor::new()
        .extract_quick_index(&mut Cursor::new(data))
        .unwrap_err();
    assert!(matches!(err, BitvueError::Parse { .. }), "{err:?}");
}

// ---------------------------------------------------------------------------
// AV1 full index
// ---------------------------------------------------------------------------

/// An OBU with `obu_extension_flag` set, extension byte `ext`, a size field and `payload` bytes.
fn obu_ext(obu_type: u8, ext: u8, payload: usize) -> Vec<u8> {
    let mut out = obu(obu_type, payload);
    out[0] |= 0x04;
    out.insert(1, ext);
    out
}

fn full_sizes(data: Vec<u8>) -> Vec<(u64, u64)> {
    Av1IndexExtractor::new()
        .extract_full_index(&mut Cursor::new(data), None, None)
        .unwrap()
        .iter()
        .map(|f| (f.byte_offset, f.size))
        .collect()
}

#[test]
fn av1_full_frame_size_counts_header_size_field_and_payload() {
    // #875 repro: the sequence header is 1 + 1 + 2 bytes, the frame 1 + 1 + 3.
    let data = vec![0x12, 0x00, 0x0A, 0x02, 0, 0, 0x32, 0x03, 1, 2, 3];
    assert_eq!(full_sizes(data), vec![(2, 4), (6, 5)]);
    // A two-byte size field counts both bytes.
    let parts = [obu(SEQ, 1), obu(FRAME, 200)];
    let at = offsets(&parts);
    assert_eq!(full_sizes(concat(&parts)), vec![(at[0], 3), (at[1], 203)]);
}

#[test]
fn av1_extension_byte_is_not_read_as_the_size() {
    // #875 repro: header 0x0E has obu_extension_flag; 0x08 is the extension, 0x02 the size.
    let data = vec![0x0E, 0x08, 0x02, 0xAA, 0xAA, 0x32, 0x01, 0xAA];
    assert_eq!(full_sizes(data.clone()), vec![(0, 5), (5, 3)]);
    let qi = Av1IndexExtractor::new()
        .extract_quick_index(&mut Cursor::new(data))
        .unwrap();
    let got: Vec<u64> = qi.seek_points.iter().map(|s| s.byte_offset).collect();
    assert_eq!(got, vec![0, 5]);
}

#[test]
fn av1_extension_byte_cut_short_is_an_error() {
    let data = vec![(FRAME << 3) | 0x06];
    let err = full(&Av1IndexExtractor::new(), data.clone()).unwrap_err();
    assert!(matches!(err, BitvueError::Io(_)), "{err:?}");
    let err = Av1IndexExtractor::new()
        .extract_quick_index(&mut Cursor::new(data))
        .unwrap_err();
    assert!(matches!(err, BitvueError::Io(_)), "{err:?}");
}

#[test]
fn av1_read_error_before_the_end_is_reported_not_truncated() {
    // #875: a non-EOF I/O error is not the end of the stream. The scan only reads headers, so
    // a failure inside the last payload is never seen; any failure it does see is an error and
    // never a shorter index.
    let parts = [obu(SEQ, 3), obu(FRAME, 130), obu(FRAME, 2)];
    let at = offsets(&parts);
    let data = concat(&parts);
    let all = full(&Av1IndexExtractor::new(), data.clone()).unwrap();
    let mut errors = 0;
    for fail_at in 0..data.len() as u64 {
        // The reader fails every read at or past `fail_at`; the last read is the last OBU's
        // two header bytes.
        let in_header = fail_at < at[2] + 2;
        let mut reader = FailingReader {
            inner: Cursor::new(data.clone()),
            fail_at,
        };
        match Av1IndexExtractor::new().extract_full_index(&mut reader, None, None) {
            Ok(frames) => {
                assert!(!in_header, "full, fail_at {fail_at}");
                let got: Vec<u64> = frames.iter().map(|f| f.byte_offset).collect();
                assert_eq!(got, all, "full, fail_at {fail_at}");
            }
            Err(err) => {
                assert!(in_header, "full, fail_at {fail_at}");
                assert!(
                    matches!(err, BitvueError::Io(ref e) if e.kind() == io::ErrorKind::Other),
                    "full, fail_at {fail_at}: {err:?}"
                );
                errors += 1;
            }
        }
        let mut reader = FailingReader {
            inner: Cursor::new(data.clone()),
            fail_at,
        };
        let quick = Av1IndexExtractor::new().extract_quick_index(&mut reader);
        assert_eq!(quick.is_err(), in_header, "quick, fail_at {fail_at}");
    }
    assert_eq!(errors, at[2] + 2);
}

#[test]
fn av1_full_types_and_skipped_obus_without_callbacks() {
    let parts = [
        obu(TD, 0),
        obu(SEQ, 4),
        obu(METADATA, 2),
        obu(FRAME, 6),
        obu(TD, 0),
        obu(FRAME_HEADER, 3),
    ];
    let at = offsets(&parts);
    let frames = Av1IndexExtractor::new()
        .extract_full_index(&mut Cursor::new(concat(&parts)), None, None)
        .unwrap();
    let got: Vec<_> = frames
        .iter()
        .map(|f| {
            (
                f.display_idx,
                f.decode_idx,
                f.byte_offset,
                f.is_keyframe,
                f.frame_type.clone().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            (0, 0, at[1], true, "I".to_string()),
            (1, 1, at[3], true, "I".to_string()),
            (2, 2, at[5], false, "P".to_string()),
        ]
    );
}

#[test]
fn av1_full_stops_at_an_obu_without_size_field() {
    let mut data = concat(&[obu(SEQ, 2), obu(FRAME, 2)]);
    let first_two = offsets(&[obu(SEQ, 2), obu(FRAME, 2)]);
    data.push(FRAME << 3); // no size field
    data.extend([0xAA; 4]);
    assert_eq!(full(&Av1IndexExtractor::new(), data).unwrap(), first_two);
}

#[test]
fn av1_full_cancel_mid_scan() {
    let calls = Cell::new(0);
    let cancel = || {
        calls.set(calls.get() + 1);
        calls.get() >= 3
    };
    let data = concat(&[obu(SEQ, 2), obu(FRAME, 2), obu(FRAME, 2), obu(FRAME, 2)]);
    let err = Av1IndexExtractor::new()
        .extract_full_index(&mut Cursor::new(data), None, Some(&cancel))
        .unwrap_err();
    assert!(matches!(err, BitvueError::InvalidData(ref m) if m.contains("cancelled")));
    assert_eq!(calls.get(), 3);
}

#[test]
fn av1_full_progress_is_monotonic_and_ends_at_one() {
    let seen = RefCell::new(Vec::new());
    let progress = |p: f64, _: &str| seen.borrow_mut().push(p);
    let data = concat(&[obu(SEQ, 2), obu(FRAME, 10), obu(FRAME, 1)]);
    Av1IndexExtractor::new()
        .extract_full_index(&mut Cursor::new(data), Some(&progress), None)
        .unwrap();
    let seen = seen.into_inner();
    assert_eq!(seen.len(), 4); // three OBUs + completion
    assert_eq!(seen[0], 0.0);
    assert!(seen.windows(2).all(|w| w[0] < w[1]));
    assert_eq!(*seen.last().unwrap(), 1.0);
}

#[test]
fn av1_full_cut_at_every_byte_never_panics_and_keeps_a_prefix() {
    let parts = [
        obu(SEQ, 3),
        obu(FRAME, 130),
        obu(FRAME_HEADER, 2),
        obu(FRAME, 1),
    ];
    let data = concat(&parts);
    let all = full(&Av1IndexExtractor::new(), data.clone()).unwrap();
    for cut in 0..data.len() {
        match full(&Av1IndexExtractor::new(), data[..cut].to_vec()) {
            Ok(got) => assert!(all.starts_with(&got), "cut {cut}: {got:?}"),
            // Only a size field cut short is an error.
            Err(e) => assert!(matches!(e, BitvueError::Io(_)), "cut {cut}: {e:?}"),
        }
    }
}

#[test]
fn av1_read_errors_never_panic() {
    let data = concat(&[obu(SEQ, 3), obu(FRAME, 130), obu(FRAME, 2)]);
    let all = full(&Av1IndexExtractor::new(), data.clone()).unwrap();
    for fail_at in 0..=data.len() as u64 {
        let mut reader = FailingReader {
            inner: Cursor::new(data.clone()),
            fail_at,
        };
        if let Ok(frames) = Av1IndexExtractor::new().extract_full_index(&mut reader, None, None) {
            let got: Vec<u64> = frames.iter().map(|f| f.byte_offset).collect();
            assert!(all.starts_with(&got), "fail_at {fail_at}");
        }
        let mut reader = FailingReader {
            inner: Cursor::new(data.clone()),
            fail_at,
        };
        let _ = Av1IndexExtractor::new().extract_quick_index(&mut reader);
    }
}

// ---------------------------------------------------------------------------
// H.264
// ---------------------------------------------------------------------------

#[test]
fn h264_quick_ignores_parameter_sets_and_non_idr_slices() {
    // every slice at macroblock 0 (payload 0xAB): one picture each. A seek point's display
    // index is its picture's, so the IDRs are pictures 1 and 3 (#966: 0 and 1 before)
    let parts = [
        h264_nal(7, 3),
        h264_nal(8, 2),
        h264_nal(1, 4),
        h264_nal(5, 4),
        h264_nal(1, 4),
        h264_nal(5, 4),
    ];
    let at = offsets(&parts);
    let qi = H264IndexExtractor::new()
        .extract_quick_index(&mut Cursor::new(concat(&parts)))
        .unwrap();
    let got: Vec<_> = qi
        .seek_points
        .iter()
        .map(|s| (s.display_idx, s.byte_offset, s.is_keyframe))
        .collect();
    assert_eq!(got, vec![(1, at[3], true), (3, at[5], true)]);
    assert_eq!(qi.estimated_frame_count, Some(2 * 45));
}

#[test]
fn h264_quick_stops_at_one_hundred_keyframes() {
    let parts: Vec<_> = (0..101).map(|_| h264_nal(5, 1)).collect();
    let at = offsets(&parts);
    let qi = H264IndexExtractor::new()
        .extract_quick_index(&mut Cursor::new(concat(&parts)))
        .unwrap();
    assert_eq!(qi.seek_points.len(), 100);
    assert_eq!(qi.seek_points[99].byte_offset, at[99]);
    assert_eq!(qi.estimated_frame_count, Some(100 * 45));
}

#[test]
fn h264_start_code_with_no_header_byte_at_the_end() {
    let mut data = h264_nal(5, 3);
    data.extend([0, 0, 0, 1]);
    let qi = H264IndexExtractor::new()
        .extract_quick_index(&mut Cursor::new(data.clone()))
        .unwrap();
    assert_eq!(qi.seek_points.len(), 1);
    let frames = H264IndexExtractor::new()
        .extract_full_index(&mut Cursor::new(data.clone()), None, None)
        .unwrap();
    assert_eq!(frames.len(), 1);
    // The frame runs up to the trailing start code.
    assert_eq!(frames[0].size, 8);
}

#[test]
fn h264_only_parameter_sets_is_an_error() {
    let data = concat(&[h264_nal(7, 3), h264_nal(8, 2)]);
    assert!(H264IndexExtractor::new()
        .extract_quick_index(&mut Cursor::new(data.clone()))
        .is_err());
    assert!(matches!(
        full(&H264IndexExtractor::new(), data),
        Err(BitvueError::Parse { .. })
    ));
}

#[test]
fn h264_full_cancel_mid_scan() {
    let calls = Cell::new(0);
    let cancel = || {
        calls.set(calls.get() + 1);
        calls.get() >= 2
    };
    let data = concat(&[h264_nal(5, 4), h264_nal(1, 4), h264_nal(1, 4)]);
    let err = H264IndexExtractor::new()
        .extract_full_index(&mut Cursor::new(data.clone()), None, Some(&cancel))
        .unwrap_err();
    assert!(matches!(err, BitvueError::InvalidData(ref m) if m.contains("cancelled")));
    assert_eq!(calls.get(), 2);
    // A callback that never cancels lets the scan finish.
    let never = || false;
    let frames = H264IndexExtractor::new()
        .extract_full_index(&mut Cursor::new(data), None, Some(&never))
        .unwrap();
    assert_eq!(frames.len(), 3);
}

#[test]
fn h264_full_cut_at_every_byte_never_panics_and_keeps_a_prefix() {
    let parts = [
        h264_nal(7, 2),
        h264_nal(5, 6),
        h264_nal(1, 5),
        h264_nal(1, 3),
    ];
    let data = concat(&parts);
    let all = full(&H264IndexExtractor::new(), data.clone()).unwrap();
    assert_eq!(all, offsets(&parts)[1..].to_vec());
    for cut in 0..data.len() {
        match full(&H264IndexExtractor::new(), data[..cut].to_vec()) {
            Ok(got) => assert!(all.starts_with(&got), "cut {cut}: {got:?}"),
            Err(e) => assert!(matches!(e, BitvueError::Parse { .. }), "cut {cut}: {e:?}"),
        }
    }
}

#[test]
fn h264_read_errors_never_panic() {
    let data = concat(&[h264_nal(5, 6), h264_nal(1, 5)]);
    for fail_at in 0..=data.len() as u64 {
        let mut reader = FailingReader {
            inner: Cursor::new(data.clone()),
            fail_at,
        };
        let _ = H264IndexExtractor::new().extract_full_index(&mut reader, None, None);
        let mut reader = FailingReader {
            inner: Cursor::new(data.clone()),
            fail_at,
        };
        let _ = H264IndexExtractor::new().extract_quick_index(&mut reader);
    }
}

// ---------------------------------------------------------------------------
// Factory
// ---------------------------------------------------------------------------

#[test]
fn factory_disabled_codecs_are_unsupported_and_keep_their_name_in_the_error() {
    for name in ["hevc", "h265", "H.265", "vvc", "h266", "h.266", "vp9"] {
        let e = ExtractorFactory::create(name);
        assert!(!e.is_supported(), "{name}");
        assert_eq!(e.codec_name(), "Unsupported");
        match e.extract_quick_index(&mut Cursor::new(vec![0u8; 4])) {
            Err(BitvueError::UnsupportedCodec(c)) => assert_eq!(c, name),
            other => panic!("{name}: {other:?}"),
        }
    }
    for ext in ["265", "hevc", "266", "VVC", "vp9", "mp4"] {
        let e = ExtractorFactory::from_extension(ext);
        assert!(!e.is_supported(), "{ext}");
        assert!(matches!(
            e.extract_full_index(&mut Cursor::new(vec![]), None, None),
            Err(BitvueError::UnsupportedCodec(ref c)) if c == ext
        ));
    }
    for ext in ["obu", "AV1", "h264", "264"] {
        assert!(
            ExtractorFactory::from_extension(ext).is_supported(),
            "{ext}"
        );
    }
    assert_eq!(ExtractorFactory::create("AVC").codec_name(), "H.264");
}

// ---------------------------------------------------------------------------
// AV1 quick vs full (differential)
// ---------------------------------------------------------------------------

fn arb_obu() -> impl Strategy<Value = (u8, Option<u8>, usize)> {
    (
        prop_oneof![
            Just(SEQ),
            Just(TD),
            Just(FRAME_HEADER),
            Just(METADATA),
            Just(FRAME)
        ],
        proptest::option::of(any::<u8>()),
        prop_oneof![Just(0usize), 1usize..4, 120usize..140],
    )
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 128,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    /// Quick seek points are the first (up to five) keyframe OBUs of the full index, every full
    /// entry covers exactly its OBU, and both agree with the generator's layout.
    #[test]
    fn prop_av1_quick_matches_full_and_the_layout(
        obus in proptest::collection::vec(arb_obu(), 1..12),
    ) {
        let parts: Vec<Vec<u8>> = obus
            .iter()
            .map(|&(t, ext, n)| match ext {
                Some(e) => obu_ext(t, e, n),
                None => obu(t, n),
            })
            .collect();
        let at = offsets(&parts);
        let data = concat(&parts);
        let want: Vec<(u64, u64, bool)> = obus
            .iter()
            .enumerate()
            .filter(|(_, o)| matches!(o.0, SEQ | FRAME_HEADER | FRAME))
            .map(|(i, o)| (at[i], parts[i].len() as u64, o.0 != FRAME_HEADER))
            .collect();
        let got: Vec<(u64, u64, bool)> = Av1IndexExtractor::new()
            .extract_full_index(&mut Cursor::new(data.clone()), None, None)
            .unwrap()
            .iter()
            .map(|f| (f.byte_offset, f.size, f.is_keyframe))
            .collect();
        prop_assert_eq!(&got, &want);

        let keys: Vec<u64> = want.iter().filter(|w| w.2).map(|w| w.0).take(5).collect();
        let quick = Av1IndexExtractor::new().extract_quick_index(&mut Cursor::new(data));
        if keys.is_empty() {
            prop_assert!(quick.is_err());
        } else {
            let quick: Vec<u64> = quick.unwrap().seek_points.iter().map(|s| s.byte_offset).collect();
            prop_assert_eq!(quick, keys);
        }
    }
}
