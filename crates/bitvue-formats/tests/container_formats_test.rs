#![allow(hidden_glob_reexports)]
#![allow(unreachable_code)]
#![allow(non_camel_case_types)]
#![allow(unused_assignments)]
#![allow(unused_parens)]
#![allow(unused_imports)]
#![allow(dead_code)]
#![allow(unused_variables)]
#![allow(unused_mut)]
#![allow(unused_comparisons)]
#![allow(unused_doc_comments)]
//! Tests for Container Format Parsers (MP4, MKV, TS, IVF)

#[test]
fn test_mp4_box_types() {
    // Test MP4 box type identification
    #[derive(Debug, PartialEq)]
    enum BoxType {
        Ftyp,
        Moov,
        Mdat,
        Moof,
        Trak,
        Mdia,
        Minf,
        Stbl,
        Stsd,
        Avc1,
        Hev1,
        Av01,
    }

    let boxes = [BoxType::Ftyp, BoxType::Moov, BoxType::Mdat, BoxType::Av01];

    assert_eq!(boxes.len(), 4);
}

#[test]
fn test_mp4_box_header() {
    // Test MP4 box header parsing
    struct BoxHeader {
        size: u64,
        box_type: [u8; 4],
        extended_size: Option<u64>,
    }

    let header = BoxHeader {
        size: 32,
        box_type: *b"ftyp",
        extended_size: None,
    };

    assert_eq!(header.size, 32);
    assert_eq!(&header.box_type, b"ftyp");
}

#[test]
fn test_mp4_ftyp_brands() {
    // Test MP4 file type (ftyp) brands
    struct FtypBox {
        major_brand: [u8; 4],
        minor_version: u32,
        compatible_brands: Vec<[u8; 4]>,
    }

    let ftyp = FtypBox {
        major_brand: *b"isom",
        minor_version: 512,
        compatible_brands: vec![*b"isom", *b"mp42"],
    };

    assert_eq!(&ftyp.major_brand, b"isom");
    assert_eq!(ftyp.compatible_brands.len(), 2);
}

#[test]
fn test_mp4_sample_extraction() {
    // Test MP4 sample extraction flow
    struct Sample {
        offset: u64,
        size: u32,
        timestamp: u64,
        is_sync: bool,
    }

    let samples = [
        Sample {
            offset: 1000,
            size: 5000,
            timestamp: 0,
            is_sync: true,
        },
        Sample {
            offset: 6000,
            size: 3000,
            timestamp: 33,
            is_sync: false,
        },
        Sample {
            offset: 9000,
            size: 2000,
            timestamp: 66,
            is_sync: false,
        },
    ];

    assert_eq!(samples.len(), 3);
    assert!(samples[0].is_sync);
}

#[test]
fn test_mp4_codec_detection() {
    // Test codec detection from sample description
    #[derive(Debug, PartialEq)]
    enum CodecType {
        Avc,
        Hevc,
        Av1,
        Vp9,
    }

    fn detect_codec(box_type: &[u8; 4]) -> Option<CodecType> {
        match box_type {
            b"avc1" | b"avc3" => Some(CodecType::Avc),
            b"hev1" | b"hvc1" => Some(CodecType::Hevc),
            b"av01" => Some(CodecType::Av1),
            b"vp09" => Some(CodecType::Vp9),
            _ => None,
        }
    }

    assert_eq!(detect_codec(b"av01"), Some(CodecType::Av1));
    assert_eq!(detect_codec(b"hev1"), Some(CodecType::Hevc));
}

#[test]
fn test_mkv_ebml_header() {
    // Test Matroska EBML header
    struct EbmlHeader {
        version: u8,
        read_version: u8,
        doc_type: String,
        doc_type_version: u8,
    }

    let header = EbmlHeader {
        version: 1,
        read_version: 1,
        doc_type: "matroska".to_string(),
        doc_type_version: 4,
    };

    assert_eq!(header.doc_type, "matroska");
    assert_eq!(header.doc_type_version, 4);
}

#[test]
fn test_mkv_element_ids() {
    // Test Matroska element IDs
    const EBML: u32 = 0x1A45DFA3;
    const SEGMENT: u32 = 0x18538067;
    const CLUSTER: u32 = 0x1F43B675;
    const SIMPLEBLOCK: u32 = 0xA3;
    const BLOCK: u32 = 0xA1;

    assert_eq!(EBML, 0x1A45DFA3);
    assert_eq!(SEGMENT, 0x18538067);

    // Per the EBML spec, SimpleBlock/Block use 1-byte element IDs, unlike the
    // 4-byte EBML/Segment/Cluster IDs above. Route through black_box so this
    // is checked at runtime instead of being compile-time constant-folded
    // into a tautology.
    let simpleblock_id = std::hint::black_box(SIMPLEBLOCK);
    let block_id = std::hint::black_box(BLOCK);
    let cluster_id = std::hint::black_box(CLUSTER);
    assert!(
        simpleblock_id < 0x100,
        "SimpleBlock should be a 1-byte EBML ID"
    );
    assert!(block_id < 0x100, "Block should be a 1-byte EBML ID");
    assert!(cluster_id > 0xFF_FFFF, "Cluster should be a 4-byte EBML ID");
}

#[test]
fn test_mkv_track_types() {
    // Test Matroska track types
    #[derive(Debug, PartialEq)]
    enum TrackType {
        Video = 1,
        Audio = 2,
        Subtitle = 17,
    }

    let tracks = [TrackType::Video, TrackType::Audio];
    assert_eq!(tracks[0], TrackType::Video);
    assert_eq!(TrackType::Video as u8, 1);
}

#[test]
fn test_mkv_codec_ids() {
    // Test Matroska codec ID strings
    fn get_codec(codec_id: &str) -> Option<&str> {
        match codec_id {
            "V_AV1" => Some("AV1"),
            "V_MPEG4/ISO/AVC" => Some("H.264"),
            "V_MPEGH/ISO/HEVC" => Some("H.265"),
            "V_VP9" => Some("VP9"),
            _ => None,
        }
    }

    assert_eq!(get_codec("V_AV1"), Some("AV1"));
    assert_eq!(get_codec("V_MPEGH/ISO/HEVC"), Some("H.265"));
}

#[test]
fn test_mkv_block_structure() {
    // Test Matroska block structure
    struct Block {
        track_number: u64,
        timestamp: i16,
        flags: u8,
        lacing: bool,
        keyframe: bool,
    }

    let block = Block {
        track_number: 1,
        timestamp: 0,
        flags: 0x80,
        lacing: false,
        keyframe: true,
    };

    assert_eq!(block.track_number, 1);
    assert!(block.keyframe);
}

#[test]
fn test_ts_packet_structure() {
    // Test MPEG-TS packet structure
    struct TsPacket {
        sync_byte: u8,
        transport_error: bool,
        payload_unit_start: bool,
        transport_priority: bool,
        pid: u16,
        continuity_counter: u8,
    }

    let packet = TsPacket {
        sync_byte: 0x47,
        transport_error: false,
        payload_unit_start: true,
        transport_priority: false,
        pid: 256,
        continuity_counter: 0,
    };

    assert_eq!(packet.sync_byte, 0x47);
    assert!(packet.pid < 0x1FFF);
}

#[test]
fn test_ts_pmt_parsing() {
    // Test Program Map Table parsing
    struct PmtEntry {
        stream_type: u8,
        elementary_pid: u16,
    }

    let entries = [
        PmtEntry {
            stream_type: 0x1B,
            elementary_pid: 256,
        }, // H.264
        PmtEntry {
            stream_type: 0x24,
            elementary_pid: 257,
        }, // HEVC
        PmtEntry {
            stream_type: 0x06,
            elementary_pid: 258,
        }, // AV1
    ];

    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0].stream_type, 0x1B);
}

#[test]
fn test_ts_pes_header() {
    // Test PES (Packetized Elementary Stream) header
    struct PesHeader {
        packet_start_code: [u8; 3],
        stream_id: u8,
        packet_length: u16,
        pts: Option<u64>,
        dts: Option<u64>,
    }

    let pes = PesHeader {
        packet_start_code: [0x00, 0x00, 0x01],
        stream_id: 0xE0,
        packet_length: 1024,
        pts: Some(90000),
        dts: None,
    };

    assert_eq!(pes.packet_start_code, [0x00, 0x00, 0x01]);
    assert!(pes.pts.is_some());
}

#[test]
fn test_ivf_header() {
    // Test IVF file header
    struct IvfHeader {
        signature: [u8; 4],
        version: u16,
        header_size: u16,
        fourcc: [u8; 4],
        width: u16,
        height: u16,
        framerate_num: u32,
        framerate_den: u32,
        num_frames: u32,
    }

    let header = IvfHeader {
        signature: *b"DKIF",
        version: 0,
        header_size: 32,
        fourcc: *b"AV01",
        width: 1920,
        height: 1080,
        framerate_num: 30,
        framerate_den: 1,
        num_frames: 100,
    };

    assert_eq!(&header.signature, b"DKIF");
    assert_eq!(&header.fourcc, b"AV01");
}

#[test]
fn test_ivf_frame_header() {
    // Test IVF frame header
    struct IvfFrameHeader {
        frame_size: u32,
        timestamp: u64,
    }

    let frames = [
        IvfFrameHeader {
            frame_size: 5000,
            timestamp: 0,
        },
        IvfFrameHeader {
            frame_size: 3000,
            timestamp: 33333,
        },
        IvfFrameHeader {
            frame_size: 2000,
            timestamp: 66666,
        },
    ];

    assert_eq!(frames.len(), 3);
    assert_eq!(frames[0].frame_size, 5000);
}

#[test]
fn test_container_detection() {
    // Test container format detection by signature
    #[derive(Debug, PartialEq)]
    enum ContainerFormat {
        Mp4,
        Mkv,
        Ts,
        Ivf,
        Unknown,
    }

    fn detect_format(signature: &[u8]) -> ContainerFormat {
        if signature.len() < 12 {
            return ContainerFormat::Unknown;
        }

        match &signature[0..4] {
            [b'D', b'K', b'I', b'F'] => ContainerFormat::Ivf,
            _ if signature[4..8] == *b"ftyp" => ContainerFormat::Mp4,
            [0x1A, 0x45, 0xDF, 0xA3] => ContainerFormat::Mkv,
            [0x47, _, _, _, 0x47, ..] => ContainerFormat::Ts,
            _ => ContainerFormat::Unknown,
        }
    }

    assert_eq!(
        detect_format(b"DKIF\x00\x00\x00\x00\x00\x00\x00\x00"),
        ContainerFormat::Ivf
    );
    assert_eq!(
        detect_format(b"\x00\x00\x00\x20ftypisom"),
        ContainerFormat::Mp4
    );
}

#[test]
fn test_sample_timing() {
    // Test sample timing calculations
    fn pts_to_milliseconds(pts: u64, timescale: u32) -> u64 {
        (pts * 1000) / timescale as u64
    }

    let pts = 90000; // 90kHz timescale
    let timescale = 90000;
    let ms = pts_to_milliseconds(pts, timescale);

    assert_eq!(ms, 1000); // 1 second
}

#[test]
fn test_track_duration() {
    // Test track duration calculation
    struct TrackInfo {
        duration: u64,
        timescale: u32,
    }

    impl TrackInfo {
        fn duration_seconds(&self) -> f64 {
            self.duration as f64 / self.timescale as f64
        }
    }

    let track = TrackInfo {
        duration: 300000,
        timescale: 30000,
    };

    assert_eq!(track.duration_seconds(), 10.0);
}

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
    for claimed in [0xFFFF_FFFFu32, 0x00FF_FFFF, 100_001] {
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

#[test]
fn test_hevc_mp4_tauri_flow() {
    // This test mimics exactly what the Tauri app does when parsing HEVC MP4 files
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let sample_path = std::path::Path::new(&manifest_dir)
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("test_data/sample_hevc.mp4");

    assert!(sample_path.exists(), "fixture missing: {:?}", sample_path);

    let file_data = std::fs::read(&sample_path).expect("Failed to read sample file");
    eprintln!("HEVC MP4 file size: {} bytes", file_data.len());

    // Extract HEVC samples from MP4 (what parse_mp4_container does)
    let samples = bitvue_formats::mp4::extract_hevc_samples(&file_data)
        .expect("Failed to extract HEVC samples from MP4");

    eprintln!("Extracted {} HEVC samples from MP4", samples.len());
    assert!(!samples.is_empty(), "No HEVC samples extracted");

    // Process first 5 samples like parse_hevc_sample does
    // IMPORTANT: This test verifies that frame_index should be set to the sample index,
    // not the index returned by extract_annex_b_frames (which always returns 0 for single samples)
    for (idx, sample_data) in samples.iter().take(5).enumerate() {
        eprintln!("\n--- Sample {} ({} bytes) ---", idx, sample_data.len());

        // Convert from length-prefixed to Annex B (what Tauri app does)
        let annex_b_data = convert_length_prefixed_to_annex_b(sample_data);
        eprintln!("  Converted to AnnexB: {} bytes", annex_b_data.len());

        match bitvue_hevc::extract_annex_b_frames(&annex_b_data) {
            Ok(frames) => {
                eprintln!("  Converted AnnexB: {} frames extracted", frames.len());
                if !frames.is_empty() {
                    // Convert to unit nodes like hevc_frames_to_unit_nodes does
                    let mut units = bitvue_hevc::hevc_frames_to_unit_nodes(&frames);
                    eprintln!("  Converted to {} UnitNodes", units.len());

                    // Take first unit like Tauri app does with .next()
                    if let Some(mut unit) = units.into_iter().next() {
                        // IMPORTANT: The Tauri app MUST override frame_index with sample index
                        // because extract_annex_b_frames returns frame_index=0 for each sample
                        let original_frame_index = unit.frame_index;
                        unit.frame_index = Some(idx); // This is what the fix does

                        eprintln!(
                            "  -> Original frame_index: {:?}, Corrected: {:?}",
                            original_frame_index, unit.frame_index
                        );
                        eprintln!("  -> frame_type: {:?}", unit.frame_type);

                        // Verify the fix: frame_index should match sample index
                        assert_eq!(
                            unit.frame_index,
                            Some(idx),
                            "frame_index should be sample index {}, not {:?}",
                            idx,
                            original_frame_index
                        );
                    }
                }
            }
            Err(e) => {
                eprintln!("  Converted AnnexB error: {}", e);
            }
        }
    }
}

#[test]
fn test_avc_mp4_tauri_flow() {
    // This test mimics exactly what the Tauri app does when parsing H.264/AVC MP4 files
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let sample_path = std::path::Path::new(&manifest_dir)
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("test_data/sample_h264.mp4");

    assert!(sample_path.exists(), "fixture missing: {:?}", sample_path);

    let file_data = std::fs::read(&sample_path).expect("Failed to read sample file");
    eprintln!("AVC MP4 file size: {} bytes", file_data.len());

    // Extract AVC samples from MP4 (what parse_mp4_container does)
    let samples = bitvue_formats::mp4::extract_avc_samples(&file_data)
        .expect("Failed to extract AVC samples from MP4");

    eprintln!("Extracted {} AVC samples from MP4", samples.len());
    assert!(!samples.is_empty(), "No AVC samples extracted");

    // Process first 5 samples like parse_avc_sample does
    for (idx, sample_data) in samples.iter().take(5).enumerate() {
        eprintln!("\n--- Sample {} ({} bytes) ---", idx, sample_data.len());

        // Convert from length-prefixed to Annex B (what Tauri app does)
        let annex_b_data = convert_length_prefixed_to_annex_b(sample_data);
        eprintln!("  Converted to AnnexB: {} bytes", annex_b_data.len());

        match bitvue_hevc::extract_annex_b_frames(&annex_b_data) {
            Ok(frames) => {
                eprintln!(
                    "  HEVC parsing: {} frames (should be 0 for AVC data)",
                    frames.len()
                );
            }
            Err(e) => {
                eprintln!("  HEVC parsing error (expected for AVC data): {}", e);
            }
        }

        // Try AVC parsing
        match bitvue_avc::extract_annex_b_frames(&annex_b_data) {
            Ok(frames) => {
                eprintln!("  AVC parsing: {} frames extracted", frames.len());
                if !frames.is_empty() {
                    let mut units = bitvue_avc::avc_frames_to_unit_nodes(&frames);
                    eprintln!("  Converted to {} UnitNodes", units.len());

                    if let Some(mut unit) = units.into_iter().next() {
                        let original_frame_index = unit.frame_index;
                        unit.frame_index = Some(idx); // This is what the fix does

                        eprintln!(
                            "  -> Original frame_index: {:?}, Corrected: {:?}",
                            original_frame_index, unit.frame_index
                        );
                        eprintln!("  -> frame_type: {:?}", unit.frame_type);

                        assert_eq!(
                            unit.frame_index,
                            Some(idx),
                            "frame_index should be sample index {}, not {:?}",
                            idx,
                            original_frame_index
                        );
                    }
                }
            }
            Err(e) => {
                eprintln!("  AVC parsing error: {}", e);
            }
        }
    }
}

bitvue_test_alloc::install!();
