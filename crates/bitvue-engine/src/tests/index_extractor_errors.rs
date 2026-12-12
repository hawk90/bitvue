//! Index extractor: truncated input, I/O error injection, limits and callbacks (#574).

use crate::{Av1IndexExtractor, BitvueError, ExtractorFactory, H264IndexExtractor, IndexExtractor};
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
fn av1_quick_zero_size_obu_ends_the_scan() {
    // A sequence header with an explicit size of 0 is recorded, then the scan stops there.
    let data = concat(&[obu(SEQ, 0), obu(FRAME, 3)]);
    let qi = Av1IndexExtractor::new()
        .extract_quick_index(&mut Cursor::new(data))
        .unwrap();
    assert_eq!(qi.seek_points.len(), 1);
    assert_eq!(qi.seek_points[0].byte_offset, 0);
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
    assert_eq!(got, vec![(0, at[3], true), (1, at[5], true)]);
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
