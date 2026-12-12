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

bitvue_test_alloc::install!();
