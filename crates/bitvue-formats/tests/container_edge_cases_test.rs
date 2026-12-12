//! Edge cases of MP4 and Matroska files, each on a synthesized file through the public API.
//!
//! This file used to hold 34 `#[ignore]`d placeholders with empty or commented-out bodies. The
//! ones about what this crate parses are real tests below (the giant/zero box sizes, nesting and
//! fragment cases are in `container_branch_gaps_test.rs`). Dropped: endianness checks that only
//! tested `u32::from_be_bytes`, path/permission/symlink checks (this crate opens no file except in
//! `container::detect_*`, tested at the end), and Matroska lacing/SeekHead/Cues cases (not parsed).

mod common;

use bitvue_formats::container::{self, ContainerFormat};
use bitvue_formats::{mkv, mp4};
use common::*;

// ---------------------------------------------------------------------------------------------
// MP4
// ---------------------------------------------------------------------------------------------

/// A box whose size is exactly the rest of the file parses; one byte more is an error.
#[test]
fn mp4_box_size_exactly_the_file_size() {
    let ftyp = bx(b"ftyp", b"isom\0\0\0\0mp41");
    assert_eq!(
        mp4::parse_mp4(&ftyp).unwrap().brand.as_deref(),
        Some("isom")
    );
    let mut over = ftyp.clone();
    over[3] += 1;
    assert!(mp4::parse_mp4(&over)
        .unwrap_err()
        .to_string()
        .contains("beyond file"));
}

/// No `stsd`: the samples have no codec, so no extractor accepts them.
#[test]
fn mp4_without_sample_description() {
    let file = movie_with_stbl(&[stsz(&[4]), stco(&[0]), stsc(&[(1, 1)])]);
    assert_eq!(mp4::parse_mp4(&file).unwrap().codec, None);
    let err = mp4::extract_av1_samples(&file).unwrap_err().to_string();
    assert!(err.contains("No codec information"), "{err}");
}

/// `stsd` with two entries: the first names the codec. With zero entries there is none.
#[test]
fn mp4_sample_description_entry_counts() {
    let mut p = be32(&[2, 16]);
    p.extend_from_slice(b"av01");
    p.extend_from_slice(&[0; 4]);
    p.extend_from_slice(&be32(&[16]));
    p.extend_from_slice(b"avc1");
    p.extend_from_slice(&[0; 4]);
    let two = movie_with_stbl(&[full(b"stsd", 0, &p)]);
    assert_eq!(mp4::parse_mp4(&two).unwrap().codec.as_deref(), Some("av01"));

    let none = movie_with_stbl(&[full(b"stsd", 0, &be32(&[0]))]);
    assert_eq!(mp4::parse_mp4(&none).unwrap().codec, None);
}

/// A chunk offset of `u32::MAX` parses, and extraction refuses the sample beyond the file.
#[test]
fn mp4_chunk_offset_at_u32_max() {
    let file = movie_with_stbl(&[
        stsd(b"av01"),
        stsz(&[4]),
        stco(&[u32::MAX]),
        stsc(&[(1, 1)]),
    ]);
    assert_eq!(
        mp4::parse_mp4(&file).unwrap().sample_offsets,
        [u32::MAX as u64]
    );
    let err = mp4::extract_av1_samples(&file).unwrap_err().to_string();
    assert!(err.contains("exceeds file size"), "{err}");
}

/// Timescale 0 is stored as is (no division happens while parsing).
#[test]
fn mp4_timescale_zero() {
    let mdhd = full(b"mdhd", 0, &be32(&[0, 0, 0, 0]));
    let file = bx(b"moov", &bx(b"trak", &bx(b"mdia", &mdhd)));
    assert_eq!(mp4::parse_mp4(&file).unwrap().timescale, 0);
    // version 1: 64-bit times, then the timescale
    let mut p = vec![0; 16];
    p.extend_from_slice(&be32(&[90_000, 0]));
    let file = bx(b"moov", &bx(b"trak", &bx(b"mdia", &full(b"mdhd", 1, &p))));
    assert_eq!(mp4::parse_mp4(&file).unwrap().timescale, 90_000);
}

/// Sample durations of `u32::MAX` add up in 64 bits: no wrap in the timestamps.
#[test]
fn mp4_maximum_sample_durations() {
    let stts = full(b"stts", 0, &be32(&[1, 3, u32::MAX]));
    let info = mp4::parse_mp4(&movie_with_stbl(&[stts])).unwrap();
    let d = u32::MAX as u64;
    assert_eq!(info.timestamps, [0, d, 2 * d]);
    assert_eq!(info.presentation_timestamps, info.timestamps);
}

/// Composition offsets move PTS both ways, and a negative one below DTS 0 saturates at 0.
#[test]
fn mp4_composition_offsets_saturate_at_zero() {
    let stts = full(b"stts", 0, &be32(&[1, 3, 100]));
    let ctts = full(
        b"ctts",
        1,
        &be32(&[3, 1, 200, 1, (-50i32) as u32, 1, (-500i32) as u32]),
    );
    let info = mp4::parse_mp4(&movie_with_stbl(&[stts, ctts])).unwrap();
    assert_eq!(info.timestamps, [0, 100, 200]);
    assert_eq!(info.presentation_timestamps, [200, 50, 0]);
}

/// Edit lists are not applied: an `elst` (empty, or with a negative media time) changes nothing.
#[test]
fn mp4_edit_lists_are_ignored() {
    let base = av1_mp4(&[b"abc", b"defg"]);
    let samples = mp4::extract_av1_samples(&base).unwrap();
    for elst in [
        full(b"elst", 0, &be32(&[0])),
        full(b"elst", 0, &be32(&[1, 1000, (-1i32) as u32, 0x0001_0000])),
    ] {
        // put the edts inside the trak, in front of mdia
        let at = box_offsets(&base, b"trak")[0] + 8;
        let edts = bx(b"edts", &elst);
        let mut data = base.clone();
        data.splice(at..at, edts.iter().copied());
        for t in [b"moov", b"trak"] {
            let o = box_offsets(&data, t)[0];
            let size = u32::from_be_bytes(data[o..o + 4].try_into().unwrap()) + edts.len() as u32;
            data[o..o + 4].copy_from_slice(&size.to_be_bytes());
        }
        assert_eq!(mp4::extract_av1_samples(&data).unwrap(), samples);
    }
}

// ---------------------------------------------------------------------------------------------
// Matroska
// ---------------------------------------------------------------------------------------------

/// The EBML header must have a known size.
#[test]
fn mkv_ebml_header_with_unknown_size() {
    let mut data = EBML.to_vec();
    data.push(0xFF);
    data.extend_from_slice(&el(&SEGMENT, &[]));
    let err = mkv::parse_mkv(&data).unwrap_err().to_string();
    assert!(err.contains("unknown size"), "{err}");
}

/// A VINT byte of 0x00 has no length marker: invalid as an ID and as a size.
#[test]
fn mkv_vint_without_a_marker_bit() {
    for data in [
        vec![0x00, 0x45, 0xDF, 0xA3, 0x80],
        [&EBML[..], &[0x00, 0x80]].concat(),
    ] {
        let err = mkv::parse_mkv(&data).unwrap_err().to_string();
        assert!(err.contains("no marker bit"), "{err}");
    }
}

/// A Segment of unknown size runs to the end of the file.
#[test]
fn mkv_segment_of_unknown_size() {
    let body = [
        mkv_video_tracks("V_AV1"),
        cluster(0, &[simple_block(0, b"x")]),
        cluster(9, &[simple_block(1, b"y")]),
    ]
    .concat();
    let mut data = el(&EBML, &[]);
    data.extend_from_slice(&SEGMENT);
    data.push(0xFF);
    data.extend_from_slice(&body);
    let info = mkv::parse_mkv(&data).unwrap();
    assert_eq!(info.samples, [b"x".to_vec(), b"y".to_vec()]);
    assert_eq!(info.timestamps, [Some(0), Some(10)]);
}

/// More than 10 000 elements at one level is refused (a DoS guard), 10 000 is fine.
#[test]
fn mkv_element_count_limit_per_level() {
    let void = [0xEC, 0x80]; // Void, size 0
    for (count, ok) in [(10_000, true), (10_001, false)] {
        let data = mkv_file(&[void.repeat(count)]);
        assert_eq!(mkv::parse_mkv(&data).is_ok(), ok, "{count} elements");
    }
}

/// A Cluster with only a timecode gives no samples.
#[test]
fn mkv_empty_cluster() {
    let info = mkv::parse_mkv(&mkv_file(&[mkv_video_tracks("V_AV1"), cluster(5, &[])])).unwrap();
    assert_eq!(info.sample_count, 0);
    assert_eq!(info.codec_id.as_deref(), Some("V_AV1"));
}

/// 255 tracks, one of them video (track 200, a 2-byte track-number VINT in its blocks): that one
/// is found, and the blocks of the others are skipped.
#[test]
fn mkv_many_tracks() {
    let mut entries = Vec::new();
    for n in 1u8..=255 {
        let (kind, codec): (u8, &[u8]) = if n == 200 {
            (1, b"V_MPEG4/ISO/AVC")
        } else {
            (2, b"A_OPUS")
        };
        entries.extend(el(
            &[0xAE],
            &[el(&[0xD7], &[n]), el(&[0x83], &[kind]), el(&[0x86], codec)].concat(),
        ));
    }
    let block = |track_vint: &[u8], frame: &[u8]| {
        let mut p = track_vint.to_vec();
        p.extend_from_slice(&[0, 0, 0x80]);
        p.extend_from_slice(frame);
        el(&[0xA3], &p)
    };
    let data = mkv_file(&[
        el(&TRACKS, &entries),
        cluster(
            0,
            &[
                block(&[0x81], b"audio"),
                block(&[0x40, 200], b"video"),
                block(&[0x40, 0xFF], b"audio"),
            ],
        ),
    ]);
    let info = mkv::parse_mkv(&data).unwrap();
    assert_eq!(info.video_track_number, Some(200));
    assert_eq!(info.samples, [b"video".to_vec()]);
    assert_eq!(
        mkv::extract_avc_samples(&data).unwrap(),
        [b"video".to_vec()]
    );
}

/// A Void element larger than the rest of the file, in a Segment of unknown size: skipping it ends
/// the parse, without error and without losing what came before.
#[test]
fn mkv_void_element_past_the_end() {
    let mut data = el(&EBML, &[]);
    data.extend_from_slice(&SEGMENT);
    data.push(0xFF);
    data.extend_from_slice(&mkv_video_tracks("V_AV1"));
    data.extend_from_slice(&cluster(0, &[simple_block(0, b"z")]));
    data.extend_from_slice(&[0xEC, 0x01]);
    data.extend_from_slice(&(1u64 << 40).to_be_bytes()[1..]);
    assert_eq!(mkv::parse_mkv(&data).unwrap().samples, [b"z".to_vec()]);
}

// ---------------------------------------------------------------------------------------------
// Detection (the only file access in this crate)
// ---------------------------------------------------------------------------------------------

/// A missing file is an I/O error, not `Unknown`; an empty or tiny file falls back to the extension.
#[test]
fn detection_of_missing_empty_and_tiny_files() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.mp4");
    assert_eq!(
        container::detect_container_format(&missing)
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::NotFound
    );
    assert!(container::is_supported_format(&missing).is_err());

    for (name, format, supported) in [
        ("empty.mkv", ContainerFormat::Matroska, true),
        ("tiny.ivf", ContainerFormat::IVF, true),
        ("tiny.AVI", ContainerFormat::AVI, false),
        ("tiny.txt", ContainerFormat::Unknown, false),
    ] {
        let path = dir.path().join(name);
        std::fs::write(
            &path,
            if name.starts_with("empty") {
                &b""[..]
            } else {
                b"DKIF"
            },
        )
        .unwrap();
        assert_eq!(
            container::detect_container_format(&path).unwrap(),
            format,
            "{name}"
        );
        assert_eq!(
            container::is_supported_format(&path).unwrap(),
            supported,
            "{name}"
        );
    }
}

/// Magic bytes win over the extension.
#[test]
fn detection_prefers_magic_bytes_over_the_extension() {
    let dir = tempfile::tempdir().unwrap();
    let cases: [(&[u8], ContainerFormat); 4] = [
        (b"\0\0\0\x18ftypisom", ContainerFormat::MP4),
        (
            &[0x1A, 0x45, 0xDF, 0xA3, 0x9F, 0x42, 0x86, 0x81],
            ContainerFormat::Matroska,
        ),
        (b"RIFF\0\0\0\0AVI LIST", ContainerFormat::AVI),
        (b"DKIF\0\0\x20\0AV01", ContainerFormat::IVF),
    ];
    for (bytes, format) in cases {
        let path = dir.path().join("clip.h264");
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(container::detect_container_format(&path).unwrap(), format);
    }
    // RIFF without the AVI list type is not AVI
    let path = dir.path().join("sound.wav");
    std::fs::write(&path, b"RIFF\0\0\0\0WAVEfmt ").unwrap();
    assert_eq!(
        container::detect_container_format(&path).unwrap(),
        ContainerFormat::Unknown
    );
}

bitvue_test_alloc::install!();
