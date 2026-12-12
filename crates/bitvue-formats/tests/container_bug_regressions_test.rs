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
        assert_eq!(
            info.timestamps,
            [Some(expected)],
            "cluster {cluster} + {rel}"
        );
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
        assert_eq!(info.timestamps, [Some(pts)], "split at {split}");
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
    assert_eq!(info.timestamps, [Some(3000), Some(9000)]);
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

// ---------------------------------------------------------------------------------------------
// #888: sample tables that a few bytes expand without bound
// ---------------------------------------------------------------------------------------------

/// The per-track sample limit (`MAX_SAMPLES_PER_TRACK`, as `extract_*_samples` enforce it).
const MAX_SAMPLES: u32 = bitvue_formats::MAX_SAMPLES_PER_TRACK as u32;

/// `stsz` in fixed-size mode lists no sizes: 20 bytes ask for up to 10M entries. Several such
/// boxes in one track used to add up (30 boxes of 600 bytes: 1.2 GB, past the test allocator's
/// 1 GiB cap). They now count against one per-track total.
#[test]
fn repeated_fixed_size_stsz_boxes_count_against_one_total() {
    let fixed = |count: u32| full(b"stsz", 0, &be32(&[1, count]));
    let err = mp4::parse_mp4(&movie_with_stbl(&vec![fixed(10_000_000); 30])).unwrap_err();
    assert!(err.to_string().contains("exceeds maximum"), "{err}");

    let half = MAX_SAMPLES / 2;
    let info = mp4::parse_mp4(&movie_with_stbl(&[fixed(half), fixed(half)])).unwrap();
    assert_eq!(info.sample_sizes.len(), MAX_SAMPLES as usize);
    let err = mp4::parse_mp4(&movie_with_stbl(&[fixed(half), fixed(half + 1)])).unwrap_err();
    assert!(err.to_string().contains("exceeds maximum"), "{err}");
}

/// `stts` runs: each box was limited to 100 000 samples but boxes added up (20 boxes of 98 bytes:
/// 2M durations and 2M timestamps).
#[test]
fn repeated_stts_boxes_count_against_one_total() {
    let stts = |runs: &[(u32, u32)]| {
        let mut p = be32(&[runs.len() as u32]);
        for &(n, d) in runs {
            p.extend_from_slice(&be32(&[n, d]));
        }
        full(b"stts", 0, &p)
    };
    let full_box = stts(&[(MAX_SAMPLES, 1)]);
    let err = mp4::parse_mp4(&movie_with_stbl(&vec![full_box.clone(); 20])).unwrap_err();
    assert!(err.to_string().contains("exceeds maximum"), "{err}");

    let info = mp4::parse_mp4(&movie_with_stbl(std::slice::from_ref(&full_box))).unwrap();
    assert_eq!(info.sample_durations.len(), MAX_SAMPLES as usize);
    assert!(mp4::parse_mp4(&movie_with_stbl(&[full_box, stts(&[(1, 1)])])).is_err());
}

/// One `stts` entry may cover the whole track: a constant frame rate stream of 12 000 frames
/// (200 s at 60 fps, which ffmpeg writes as a single entry) used to fail with "Sample count per
/// entry 12000 exceeds maximum 10000".
#[test]
fn one_stts_entry_may_cover_a_long_track() {
    let stts = full(b"stts", 0, &be32(&[1, 12_000, 1500]));
    let file = movie_with_stbl(&[stsd(b"avc1"), stts, full(b"stsz", 0, &be32(&[4, 12_000]))]);
    let info = mp4::parse_mp4(&file).unwrap();
    assert_eq!(info.sample_durations.len(), 12_000);
    assert_eq!(info.timestamps.last(), Some(&(11_999 * 1500)));
}

/// Timestamps are computed once per track, not appended again for every `stbl` box (2000 empty
/// `stbl` boxes after a full one used to append 2000 copies: 1.6 GB of timestamps).
#[test]
fn repeated_stbl_boxes_do_not_duplicate_timestamps() {
    let stts = full(b"stts", 0, &be32(&[1, MAX_SAMPLES, 1]));
    let ctts = full(b"ctts", 0, &be32(&[1, MAX_SAMPLES, 2]));
    let mut minf = bx(b"stbl", &[stts, ctts].concat());
    for _ in 0..2000 {
        minf.extend_from_slice(&bx(b"stbl", &[]));
    }
    let file = bx(b"moov", &bx(b"trak", &bx(b"mdia", &bx(b"minf", &minf))));
    let info = mp4::parse_mp4(&file).unwrap();
    assert_eq!(info.timestamps.len(), MAX_SAMPLES as usize);
    assert_eq!(info.presentation_timestamps.len(), MAX_SAMPLES as usize);
    assert_eq!(info.presentation_timestamps[7], 9);
}

/// Each `trak` has its own sample limit, and all tracks used to be kept until the end of the
/// `moov`: 3000 tracks of 70 bytes, each with 100 000 fixed-size samples and durations, held
/// 3000 x 1.6 MB (4.8 GB). Only the track that is returned is kept now. At the 1 000 000 limit
/// 80 tracks are enough: kept, they would hold 80 x 16 MB, past the 1 GiB test allocator cap.
#[test]
fn many_tracks_do_not_multiply_the_sample_limit() {
    let trak = |handler: &[u8; 4]| {
        let mut hdlr = vec![0; 4];
        hdlr.extend_from_slice(handler);
        let stbl = bx(
            b"stbl",
            &[
                full(b"stsz", 0, &be32(&[1, MAX_SAMPLES])),
                full(b"stts", 0, &be32(&[1, MAX_SAMPLES, 1])),
            ]
            .concat(),
        );
        bx(
            b"trak",
            &bx(
                b"mdia",
                &[full(b"hdlr", 0, &hdlr), bx(b"minf", &stbl)].concat(),
            ),
        )
    };
    let mut traks = Vec::new();
    for _ in 0..80 {
        traks.extend_from_slice(&trak(b"soun"));
    }
    traks.extend_from_slice(&trak(b"vide"));
    let info = mp4::parse_mp4(&bx(b"moov", &traks)).unwrap();
    assert_eq!(info.handler_type.as_deref(), Some("vide"));
    assert_eq!(info.sample_sizes.len(), MAX_SAMPLES as usize);
}

/// Holding one track at a time keeps the choice it replaced: the first video track, else the
/// first track without a handler, else the first track.
#[test]
fn track_choice_is_unchanged_by_holding_one_track() {
    let trak = |handler: Option<&[u8; 4]>, size: u32| {
        let stbl = bx(b"stbl", &stsz(&[size]));
        let mut mdia = Vec::new();
        if let Some(h) = handler {
            let mut hdlr = vec![0; 4];
            hdlr.extend_from_slice(h);
            mdia.extend_from_slice(&full(b"hdlr", 0, &hdlr));
        }
        mdia.extend_from_slice(&bx(b"minf", &stbl));
        bx(b"trak", &bx(b"mdia", &mdia))
    };
    for (tracks, expected) in [
        (vec![trak(Some(b"vide"), 11), trak(Some(b"vide"), 22)], 11),
        (
            vec![
                trak(Some(b"soun"), 11),
                trak(Some(b"vide"), 22),
                trak(Some(b"vide"), 33),
            ],
            22,
        ),
        (
            vec![trak(Some(b"soun"), 11), trak(None, 22), trak(None, 33)],
            22,
        ),
        (
            vec![
                trak(None, 11),
                trak(Some(b"soun"), 22),
                trak(Some(b"vide"), 33),
            ],
            33,
        ),
        (vec![trak(Some(b"soun"), 11), trak(Some(b"text"), 22)], 11),
    ] {
        let info = mp4::parse_mp4(&bx(b"moov", &tracks.concat())).unwrap();
        assert_eq!(info.sample_sizes, [expected]);
    }
}

// ---------------------------------------------------------------------------------------------
// #889: no limit on the input length
// ---------------------------------------------------------------------------------------------

/// The caller already holds the whole file and the samples come back as slices of it, so its
/// length is not an allocation to refuse. A 60 MiB file with its `moov` at the end (not
/// "faststart"), its one sample at the end of a large `mdat`: parsed and extracted, as is an
/// all-zero input one byte over the old 50 MiB limit.
#[test]
fn mp4_larger_than_50_mib_is_parsed() {
    let filler = 60 << 20;
    let sample = b"\x12\x00\x0a\x0b\x00\x00\x00\x24";
    let ftyp = bx(b"ftyp", b"isom\0\0\0\0isomav01");
    let mut file = ftyp.clone();
    file.extend_from_slice(&((8 + filler + sample.len()) as u32).to_be_bytes());
    file.extend_from_slice(b"mdat");
    file.resize(file.len() + filler, 0);
    let offset = file.len() as u32;
    file.extend_from_slice(sample);
    file.extend_from_slice(&movie_with_stbl(&[
        stsd(b"av01"),
        stsz(&[sample.len() as u32]),
        stco(&[offset]),
        stsc(&[(1, 1)]),
    ]));
    assert!(file.len() > 60 << 20);

    let info = mp4::parse_mp4(&file).unwrap();
    assert_eq!(info.sample_offsets, [offset as u64]);
    let samples = mp4::extract_av1_samples(&file).unwrap();
    assert_eq!(samples.len(), 1);
    assert_eq!(samples[0].as_ref(), sample);
    drop(samples);
    drop(file);

    let zeros = vec![0u8; (50 << 20) + 1];
    assert_eq!(mp4::parse_mp4(&zeros).unwrap().sample_count, 0);
}

bitvue_test_alloc::install!();
