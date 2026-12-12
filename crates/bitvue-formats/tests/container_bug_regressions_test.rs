//! Regression tests for bugs found by the #577 test pass, one section per issue.

mod common;

use bitvue_formats::{mkv, mp4, ts, IvfWriter};
use common::*;

// ---------------------------------------------------------------------------------------------
// #887: timestamp overflows, TS PES edge cases, IVF frame length
// ---------------------------------------------------------------------------------------------

/// A `ctts` offset of `i32::MIN` moves PTS back by 2^31 like any other negative offset: no
/// overflow on negation, and the result saturates at 0 below DTS 0.
#[test]
fn ctts_offset_i32_min_moves_pts_back_by_2_pow_31() {
    let stts = full(b"stts", 0, &be32(&[1, 2, 0x8000_0005]));
    for version in [0u8, 1] {
        let ctts = full(b"ctts", version, &be32(&[1, 2, i32::MIN as u32]));
        let info = mp4::parse_mp4(&movie_with_stbl(&[stts.clone(), ctts])).unwrap();
        assert_eq!(info.timestamps, [0, 0x8000_0005]);
        assert_eq!(info.composition_offsets, [i32::MIN, i32::MIN]);
        assert_eq!(
            info.presentation_timestamps,
            [0, 5],
            "ctts version {version}"
        );
    }
}

fn mkv_cluster_with_timecode(timecode: u64, blocks: &[(i16, &[u8])]) -> Vec<u8> {
    let mut body = el(&[0xE7], &timecode.to_be_bytes());
    for &(rel, frame) in blocks {
        body.extend_from_slice(&simple_block(rel, frame));
    }
    mkv_file(&[mkv_video_tracks("V_AV1"), el(&CLUSTER, &body)])
}

/// Block timestamp = cluster timecode + signed relative timecode, in `u64`: no `i64` overflow,
/// no wrap of timecodes at or above 2^63, and saturation at both ends.
#[test]
fn mkv_block_timestamps_saturate_instead_of_overflowing() {
    for (cluster, rel, expected) in [
        (i64::MAX as u64, 1i16, 1u64 << 63),
        (i64::MAX as u64, i16::MAX, i64::MAX as u64 + i16::MAX as u64),
        ((1 << 63) + 5, -5, 1 << 63),
        (u64::MAX - 1, 1, u64::MAX),
        (u64::MAX, i16::MAX, u64::MAX),
        (0, -1, 0),
        (10, i16::MIN, 0),
        (40_000, i16::MIN, 40_000 - 32_768),
    ] {
        let data = mkv_cluster_with_timecode(cluster, &[(rel, b"f")]);
        let info = mkv::parse_mkv(&data).unwrap();
        assert_eq!(info.timestamps, [expected], "cluster {cluster} + {rel}");
    }
}

/// The PES packet header of a video PES split over two TS packets: the PTS is still read (the
/// AV1 path already parsed the whole reassembled PES; the H.264/HEVC path only read the first
/// TS packet's bytes).
#[test]
fn ts_pes_header_split_over_two_packets_keeps_its_pts() {
    let pts = 900_000u64;
    let header = pes_header(pts);
    let es = [0, 0, 0, 1, 0x65, 0x88, 0x84];
    for split in [4, 7, 9, 10, 13] {
        let mut data = [pat_packet(), pmt_packet(&[(0x1B, VIDEO_PID)])].concat();
        data.extend_from_slice(&ts_packet(VIDEO_PID, true, &header[..split]));
        let rest = [&header[split..], &es[..]].concat();
        data.extend_from_slice(&ts_packet(VIDEO_PID, false, &rest));

        let aus = ts::extract_avc_video_samples(&data).unwrap();
        assert_eq!(aus.len(), 1, "split at {split}");
        assert_eq!(aus[0].pts, Some(pts), "split at {split}");
        assert_eq!(aus[0].data, es);

        let mut av1 = data.clone();
        av1[TS..2 * TS].copy_from_slice(&pmt_packet(&[(0x06, VIDEO_PID)]));
        let info = ts::parse_ts(&av1).unwrap();
        assert_eq!(info.timestamps, [pts], "split at {split}");
        assert_eq!(info.samples, [es.to_vec()]);
    }
}

/// The 14-byte PES header of a video stream with a PTS.
fn pes_header(pts: u64) -> Vec<u8> {
    pes_packets(VIDEO_PID, pts, &[])[TS - 14..].to_vec()
}

/// A PES with a header and no payload is not an AV1 sample: no zero-length sample, no timestamp
/// for it, and the samples around it keep their timestamps.
#[test]
fn ts_av1_pes_without_payload_gives_no_sample() {
    let mut data = [pat_packet(), pmt_packet(&[(0x06, VIDEO_PID)])].concat();
    data.extend_from_slice(&pes_packets(VIDEO_PID, 3000, b"tu-1"));
    data.extend_from_slice(&pes_packets(VIDEO_PID, 6000, b""));
    data.extend_from_slice(&pes_packets(VIDEO_PID, 9000, b"tu-3"));
    data.extend_from_slice(&pes_packets(VIDEO_PID, 12000, b""));
    let info = ts::parse_ts(&data).unwrap();
    assert_eq!(info.samples, [b"tu-1".to_vec(), b"tu-3".to_vec()]);
    assert_eq!(info.timestamps, [3000, 9000]);
    assert_eq!(info.sample_count, 2);
    assert_eq!(
        ts::extract_av1_samples(&data).unwrap(),
        [b"tu-1".to_vec(), b"tu-3".to_vec()]
    );
}

/// IVF stores a frame's length in 32 bits: a longer frame is an error, and nothing is written.
/// The slice is zeroed memory from the system allocator, never touched, so it costs no RSS and
/// stays outside the test allocator's cap.
#[test]
fn ivf_frame_longer_than_u32_max_is_an_error() {
    use std::alloc::{GlobalAlloc, Layout, System};
    let len = u32::MAX as usize + 1;
    let layout = Layout::from_size_align(len, 1).unwrap();
    // SAFETY: `layout` has a nonzero size; the pointer is checked and freed with the same layout.
    let ptr = unsafe { System.alloc_zeroed(layout) };
    if ptr.is_null() {
        eprintln!("skipped: the system would not reserve {len} bytes");
        return;
    }
    // SAFETY: `ptr` points to `len` zeroed bytes owned by this function until the dealloc below.
    let huge = unsafe { std::slice::from_raw_parts(ptr, len) };
    let mut writer = IvfWriter::new(16, 16, 30, 1);
    let before = writer.output_size();
    let err = writer.write_frame(huge, 0).unwrap_err().to_string();
    // SAFETY: allocated above with `layout`; `huge` is not used after this.
    unsafe { System.dealloc(ptr, layout) };
    assert!(err.contains("4294967296"), "{err}");
    assert_eq!(writer.output_size(), before);
    assert_eq!(writer.frame_count(), 0);
    // the writer is still usable after the refusal
    writer.write_frame(&[1, 2, 3], 7).unwrap();
    assert_eq!(writer.frame_count(), 1);
}

bitvue_test_alloc::install!();
