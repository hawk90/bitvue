//! Container parsers on the real clips in `test_data/` (sample sizes are ffprobe's packet sizes).
//!
//! The tests that used to open this file built local structs or local `match` functions and
//! asserted on those, never calling this crate; they are gone (what they named is tested against
//! the parsers in `container_edge_cases_test.rs`, `container_branch_gaps_test.rs` and
//! `container_prop_test.rs`).

/// `ctts` entries are run lengths, so one entry's `sample_count` -- a bare `u32` -- must not be
/// trusted: a few bytes in a real file used to make `parse_mp4` push billions of offsets (#571).
#[test]
fn a_ctts_entry_claiming_billions_of_samples_is_an_error_not_an_allocation() {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let path = std::path::Path::new(&manifest_dir)
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("test_data/sample_h264.mp4");
    let original = std::fs::read(&path).expect("fixture sample_h264.mp4");
    assert!(bitvue_formats::mp4::parse_mp4(&original).is_ok());

    // Entry 21's `sample_count` (the file's ctts box holds 58 entries of 8 bytes each).
    let ctts = original.windows(4).position(|w| w == b"ctts").unwrap() - 4;
    let entry_count = u32::from_be_bytes(original[ctts + 12..ctts + 16].try_into().unwrap());
    assert!(
        entry_count > 21,
        "fixture changed: {entry_count} ctts entries"
    );
    let sample_count_at = ctts + 16 + 8 * 20;
    let past_the_limit = bitvue_formats::MAX_SAMPLES_PER_TRACK as u32 + 1;
    for claimed in [0xFFFF_FFFFu32, 0x00FF_FFFF, past_the_limit] {
        let mut bomb = original.clone();
        bomb[sample_count_at..sample_count_at + 4].copy_from_slice(&claimed.to_be_bytes());
        let err = bitvue_formats::mp4::parse_mp4(&bomb)
            .expect_err(&format!("sample_count {claimed} was accepted"));
        assert!(err.to_string().contains("exceeds maximum"), "{err}");
    }
}

#[test]
fn test_real_mp4_sample_extraction() {
    // Test real MP4 sample extraction to verify the chunk offset fix
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let sample_path = std::path::Path::new(&manifest_dir)
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("test_data/sample_h264.mp4");

    assert!(sample_path.exists(), "fixture missing: {:?}", sample_path);

    let file_data = std::fs::read(&sample_path).expect("Failed to read sample file");

    // Try AVC extraction
    match bitvue_formats::mp4::extract_avc_samples(&file_data) {
        Ok(samples) => {
            // Should extract all 60 frames from the MP4
            assert!(
                samples.len() > 50,
                "Expected at least 50 samples, got {}",
                samples.len()
            );
            eprintln!("Extracted {} samples from MP4", samples.len());

            // Verify sample positions are correct by checking sample sizes (ffprobe packet sizes of sample_h264.mp4)
            let expected_sizes = [5759, 2776, 1565, 1124, 1136, 2359, 1363, 1046, 1061, 2224];
            for (i, (sample, expected_size)) in samples
                .iter()
                .take(10)
                .zip(expected_sizes.iter())
                .enumerate()
            {
                assert_eq!(
                    sample.len(),
                    *expected_size as usize,
                    "Sample {} has wrong size: got {}, expected {}",
                    i,
                    sample.len(),
                    expected_size
                );

                // Verify sample starts with NAL unit start code (for H.264 in MP4, it's length-prefixed)
                // The first 4 bytes should be the NAL unit length
                if sample.len() >= 4 {
                    let nal_len =
                        u32::from_be_bytes([sample[0], sample[1], sample[2], sample[3]]) as usize;
                    eprintln!(
                        "Sample {}: size={}, NAL length={}",
                        i,
                        sample.len(),
                        nal_len
                    );
                    assert!(
                        nal_len > 0 && nal_len < sample.len(),
                        "Sample {} has invalid NAL length: {}",
                        i,
                        nal_len
                    );
                }
            }
        }
        Err(e) => {
            panic!("Failed to extract AVC samples: {}", e);
        }
    }

    // Also test HEVC MP4
    let hevc_path = std::path::Path::new(&manifest_dir)
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("test_data/sample_hevc.mp4");

    assert!(hevc_path.exists(), "fixture missing: {:?}", hevc_path);
    {
        let hevc_data = std::fs::read(&hevc_path).expect("Failed to read HEVC sample file");
        match bitvue_formats::mp4::extract_hevc_samples(&hevc_data) {
            Ok(samples) => {
                assert!(
                    samples.len() > 50,
                    "Expected at least 50 HEVC samples, got {}",
                    samples.len()
                );
                eprintln!("Extracted {} HEVC samples from MP4", samples.len());
            }
            Err(e) => {
                panic!("Failed to extract HEVC samples: {}", e);
            }
        }
    }
}

#[test]
fn test_hevc_annex_b_frames() {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let sample_path = std::path::Path::new(&manifest_dir)
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("test_data/sample_hevc.265");

    assert!(sample_path.exists(), "fixture missing: {:?}", sample_path);

    let file_data = std::fs::read(&sample_path).expect("Failed to read sample file");
    eprintln!("HEVC AnnexB file size: {} bytes", file_data.len());

    match bitvue_hevc::extract_annex_b_frames(&file_data) {
        Ok(frames) => {
            eprintln!("Extracted {} HEVC frames", frames.len());
            assert!(
                frames.len() >= 50,
                "Expected at least 50 HEVC frames, got {}",
                frames.len()
            );
        }
        Err(e) => {
            panic!("Failed to extract HEVC frames: {}", e);
        }
    }
}

/// Helper function to convert length-prefixed NAL units to Annex B format
fn convert_length_prefixed_to_annex_b(sample_data: &[u8]) -> Vec<u8> {
    let mut with_start_codes = Vec::new();
    let mut pos: usize = 0;
    const HEADER_SIZE: usize = 4;

    while pos
        .checked_add(HEADER_SIZE)
        .is_some_and(|end| end <= sample_data.len())
    {
        let len = u32::from_be_bytes([
            sample_data[pos],
            sample_data[pos + 1],
            sample_data[pos + 2],
            sample_data[pos + 3],
        ]) as usize;

        pos += HEADER_SIZE;

        let end_pos = match pos.checked_add(len) {
            Some(end) if end <= sample_data.len() => end,
            _ => break,
        };

        with_start_codes.extend_from_slice(&[0x00, 0x00, 0x00, 0x01]);
        with_start_codes.extend_from_slice(&sample_data[pos..end_pos]);
        pos = end_pos;
    }

    with_start_codes
}

/// Each MP4 sample converted to Annex B (4-byte length -> 4-byte start code, same size) is one
/// whole HEVC picture for `bitvue_hevc`; the desktop app indexes frames by sample for that reason.
#[test]
fn hevc_mp4_samples_are_one_frame_each_in_annex_b() {
    let file_data = fixture_bytes("sample_hevc.mp4");
    let samples = bitvue_formats::mp4::extract_hevc_samples(&file_data).unwrap();
    assert_eq!(samples.len(), 60);
    for (idx, sample) in samples.iter().take(5).enumerate() {
        let annex_b = convert_length_prefixed_to_annex_b(sample);
        assert_eq!(annex_b.len(), sample.len(), "sample {idx}");
        let frames = bitvue_hevc::extract_annex_b_frames(&annex_b).unwrap();
        assert_eq!(frames.len(), 1, "sample {idx}");
        assert_eq!(bitvue_hevc::hevc_frames_to_unit_nodes(&frames).len(), 1);
    }
}

/// The same for H.264 with `bitvue_avc`.
#[test]
fn avc_mp4_samples_are_one_frame_each_in_annex_b() {
    let file_data = fixture_bytes("sample_h264.mp4");
    let samples = bitvue_formats::mp4::extract_avc_samples(&file_data).unwrap();
    assert_eq!(samples.len(), 60);
    for (idx, sample) in samples.iter().take(5).enumerate() {
        let annex_b = convert_length_prefixed_to_annex_b(sample);
        assert_eq!(annex_b.len(), sample.len(), "sample {idx}");
        let frames = bitvue_avc::extract_annex_b_frames(&annex_b).unwrap();
        assert_eq!(frames.len(), 1, "sample {idx}");
        assert_eq!(bitvue_avc::avc_frames_to_unit_nodes(&frames).len(), 1);
    }
}

fn fixture_bytes(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/../../test_data/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn clip(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../test_data")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Oracle: ffprobe 9.1 on `ts_h264_hevc_two_programs.ts` (program 1: MP2 audio on PID 0x100, then
/// H.264 on 0x101; program 2: HEVC on 0x102; the three PMTs repeat, program 2's always last):
/// `ffprobe -show_packets -show_entries packet=stream_index,pts,size,flags -of csv`. The video
/// stream is program 1's first video stream (track-selection rule, #892), so the H.264 access
/// units come back with ffprobe's PTS, sizes and key flags, and there is no HEVC stream: the last
/// PMT seen used to win, which made this file HEVC-only and its H.264 invisible. The samples
/// widen every start code to 4 bytes: the two key units have 2 and 1 three-byte start codes in
/// the PES (counted with a script over the PES payloads), hence ffprobe's 2754 and 2027 + those.
#[test]
fn ts_with_two_programs_gives_the_first_programs_first_video_stream() {
    let data = clip("ts_h264_hevc_two_programs.ts");
    let aus = bitvue_formats::ts::extract_avc_video_samples(&data).unwrap();
    let got: Vec<(Option<u64>, usize, bool)> =
        aus.iter().map(|a| (a.pts, a.size, a.key_frame)).collect();
    assert_eq!(
        got,
        [
            (Some(126_902), 2754 + 2, true),
            (Some(130_502), 425, false),
            (Some(134_102), 2027 + 1, true),
            (Some(137_702), 480, false),
        ]
    );
    assert!(!bitvue_formats::ts::extract_avc_samples(&data)
        .unwrap()
        .is_empty());
    assert!(bitvue_formats::ts::extract_hevc_samples(&data)
        .unwrap()
        .is_empty());
    assert!(bitvue_formats::ts::extract_hevc_video_samples(&data)
        .unwrap()
        .is_empty());
    assert_eq!(bitvue_formats::ts::parse_ts(&data).unwrap().video_pid, None);
}

/// Oracle: ffprobe 9.1 on `av1_svtav1_64x64.ts` (ffmpeg's muxer writes AV1 as stream type 0x06
/// with no descriptor; ffprobe lists it as data but splits the same packets): 4 temporal units
/// with these PTS and sizes. They concatenate to the IVF-free OBU stream of the source.
#[test]
fn av1_ts_from_ffmpeg_gives_ffprobes_packets() {
    let data = clip("av1_svtav1_64x64.ts");
    let info = bitvue_formats::ts::parse_ts(&data).unwrap();
    assert_eq!(info.video_pid, Some(0x100));
    let got: Vec<(Option<u64>, usize)> = info
        .timestamps
        .iter()
        .zip(&info.samples)
        .map(|(&pts, s)| (pts, s.len()))
        .collect();
    assert_eq!(
        got,
        [
            (Some(126_000), 1300),
            (Some(129_600), 270),
            (Some(133_200), 1341),
            (Some(136_800), 199),
        ]
    );
    // the first temporal unit starts with the sequence header OBU (ffmpeg drops delimiters)
    assert_eq!(info.samples[0][0], 0x0A);
    assert_eq!(info.sample_count, 4);
}

/// Error injection, truncation at every byte of the AV1 TS: never an error or a panic; bytes
/// past the last whole 188-byte packet change nothing; the sample count never drops as the
/// prefix grows; and every sample but the last (which may be cut) is the whole file's sample.
#[test]
fn av1_ts_cut_at_every_byte_keeps_the_whole_samples_before_the_cut() {
    let data = clip("av1_svtav1_64x64.ts");
    let whole = bitvue_formats::ts::parse_ts(&data).unwrap();
    let mut previous = 0;
    for len in 0..=data.len() {
        let info = bitvue_formats::ts::parse_ts(&data[..len]).unwrap();
        let aligned = bitvue_formats::ts::parse_ts(&data[..len / 188 * 188]).unwrap();
        assert_eq!(
            (&info.samples, &info.timestamps),
            (&aligned.samples, &aligned.timestamps),
            "len {len}"
        );
        let n = info.sample_count;
        assert!(n >= previous && n <= whole.sample_count, "len {len}: {n}");
        previous = n;
        let settled = n.saturating_sub(1);
        assert_eq!(
            info.samples[..settled],
            whole.samples[..settled],
            "len {len}"
        );
        assert_eq!(info.timestamps[..n], whole.timestamps[..n], "len {len}");
    }
    assert_eq!(previous, whole.sample_count);
}

/// ffprobe 9.1 on the laced MKVs, first video stream (`-select_streams 1 -show_entries
/// packet=pts,size,flags -of csv=p=0`): PTS (ms), size, key flag. Laces (`relace_mkv.py` groups
/// `n1,f3,e2,n1,x2,e3`): frame 0 alone, 1-3 fixed-size, 4-5 EBML, 6 alone, 7-8 Xiph (501 = 255
/// run + 246), 9-11 EBML (+24 difference).
const LACED_FFPROBE: [(Option<u64>, usize, bool); 12] = [
    (Some(0), 1225, true),
    (Some(40), 9, false),
    (Some(80), 9, false),
    (Some(120), 9, false),
    (Some(160), 8, false),
    (Some(200), 534, false),
    (Some(240), 883, true),
    (Some(280), 501, false),
    (Some(320), 465, false),
    (Some(360), 504, false),
    (Some(400), 528, false),
    (Some(440), 506, false),
];

fn mkv_packets(info: &bitvue_formats::mkv::MkvInfo) -> Vec<(Option<u64>, usize, bool)> {
    (0..info.sample_count)
        .map(|i| {
            let key = info.key_frames.contains(&(i as u32 + 1));
            (info.timestamps[i], info.samples[i].len(), key)
        })
        .collect()
}

/// Oracle: ffprobe on `mkv_h264_laced.mkv` (audio track 1, H.264 tracks 2 and 3; track 2's
/// blocks laced every way the spec has). One sample per laced frame with ffprobe's PTS, size and
/// key flag; the video track is track 2, the first video track. A laced block used to be one
/// sample holding the lace header and all its frames (#892).
#[test]
fn laced_mkv_gives_ffprobes_packets() {
    let info = bitvue_formats::mkv::parse_mkv(&clip("mkv_h264_laced.mkv")).unwrap();
    assert_eq!(info.video_track_number, Some(2));
    assert_eq!(info.codec_id.as_deref(), Some("V_MPEG4/ISO/AVC"));
    assert_eq!(info.default_duration, Some(40_000_000));
    assert_eq!(info.timestamp_scale, 1_000_000);
    assert_eq!(mkv_packets(&info), LACED_FFPROBE);
    // the frames are H.264 access units of 4-byte length-prefixed NAL units that fill them
    for (i, s) in info.samples.iter().enumerate() {
        let mut at = 0;
        while at < s.len() {
            let n = u32::from_be_bytes(s[at..at + 4].try_into().unwrap()) as usize;
            at += 4 + n;
        }
        assert_eq!(at, s.len(), "sample {i}");
    }
}

/// Oracle: the same clip without the track's DefaultDuration. ffprobe leaves the PTS of every
/// laced frame after the first unset; so do we (`None`, not a made-up value).
#[test]
fn laced_mkv_without_a_default_duration_gives_ffprobes_unset_pts() {
    let info =
        bitvue_formats::mkv::parse_mkv(&clip("mkv_h264_laced_no_default_duration.mkv")).unwrap();
    assert_eq!(info.default_duration, None);
    let unset = [2, 3, 5, 8, 10, 11];
    let expected: Vec<_> = LACED_FFPROBE
        .iter()
        .enumerate()
        .map(|(i, &(pts, size, key))| (pts.filter(|_| !unset.contains(&i)), size, key))
        .collect();
    assert_eq!(mkv_packets(&info), expected);
    // the frames are the same bytes as with the DefaultDuration
    let with = bitvue_formats::mkv::parse_mkv(&clip("mkv_h264_laced.mkv")).unwrap();
    assert_eq!(info.samples, with.samples);
}

/// Oracle: ffprobe on `mkv_h264_laced_30000_1001.mkv` (30000/1001 fps, DefaultDuration
/// 33366667 ns; frames 1-14 in one Xiph lace). The lace's frames start `D * i / 14` ms after it,
/// D = 14 frame durations in whole ms (467): steps of 33 and 34, not 33 every time.
#[test]
fn laced_mkv_at_30000_1001_gives_ffprobes_pts() {
    let info = bitvue_formats::mkv::parse_mkv(&clip("mkv_h264_laced_30000_1001.mkv")).unwrap();
    let pts: Vec<u64> = info.timestamps.iter().map(|t| t.unwrap()).collect();
    assert_eq!(
        pts,
        [0, 33, 66, 99, 133, 166, 199, 233, 266, 299, 333, 366, 399, 433, 466]
    );
    let sizes: Vec<usize> = info.samples.iter().map(Vec::len).collect();
    assert_eq!(sizes, [611].into_iter().chain([9; 14]).collect::<Vec<_>>());
    assert_eq!(info.key_frames, [1]);
}

/// Error injection on the laced MKV: cut at every byte, then every byte flipped in turn. No
/// panic; a cut file that parses gives a prefix of the whole file's samples and timestamps.
#[test]
fn laced_mkv_cut_or_corrupted_at_every_byte_never_panics() {
    let data = clip("mkv_h264_laced.mkv");
    let whole = bitvue_formats::mkv::parse_mkv(&data).unwrap();
    for len in 0..data.len() {
        if let Ok(part) = bitvue_formats::mkv::parse_mkv(&data[..len]) {
            let n = part.sample_count;
            assert_eq!(part.samples[..], whole.samples[..n], "len {len}");
            assert_eq!(part.timestamps[..], whole.timestamps[..n], "len {len}");
        }
    }
    let mut corrupt = data.clone();
    for at in 0..data.len() {
        corrupt[at] ^= 0xFF;
        if let Ok(info) = bitvue_formats::mkv::parse_mkv(&corrupt) {
            let bytes: usize = info.samples.iter().map(Vec::len).sum();
            assert!(bytes <= data.len(), "byte {at}");
            assert_eq!(info.samples.len(), info.timestamps.len());
        }
        corrupt[at] = data[at];
    }
}

bitvue_test_alloc::install!();
