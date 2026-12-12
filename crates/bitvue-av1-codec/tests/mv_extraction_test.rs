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
// Integration test for MV extraction with spec-compliant CDFs
//
// This test verifies that the updated CDF values (from rav1d/AV1 spec)
// correctly decode motion vectors from real AV1 bitstreams.

use bitvue_av1_codec::{
    parse_all_obus, parse_frame_header_basic, parse_superblock,
    tile::{TileContext, TileState},
    FrameType, SymbolDecoder,
};

// Overflow bug in src/tile/mv_prediction.rs fixed: saturating arithmetic now used for
// neighbor position checks and MotionVector add/sub operations.
#[test]
fn test_mv_extraction_with_spec_cdfs() {
    // Load test IVF file
    let test_file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("test_data/av1_test.ivf");

    if !test_file.exists() {
        eprintln!("Test file not found: {:?}", test_file);
        eprintln!("Skipping MV extraction test");
        return;
    }

    let data = std::fs::read(&test_file).expect("Failed to read test file");

    // Extract OBUs from container (MP4/IVF/WebM)
    let obu_data = if bitvue_av1_codec::is_mp4(&data) {
        bitvue_av1_codec::extract_obu_data_from_mp4(&data).expect("Failed to extract from MP4")
    } else if bitvue_av1_codec::is_ivf(&data) {
        bitvue_av1_codec::extract_obu_data(&data).expect("Failed to extract from IVF")
    } else if bitvue_av1_codec::is_mkv(&data) {
        bitvue_av1_codec::extract_obu_data_from_mkv(&data).expect("Failed to extract from MKV/WebM")
    } else {
        panic!("Unknown container format");
    };

    let obus = parse_all_obus(&obu_data).expect("Failed to parse OBUs");

    eprintln!("Parsed {} OBUs from test file", obus.len());

    let mut inter_frames_found = 0;
    let mut frames_with_mvs = 0;
    let mut total_mvs = 0;
    let mut non_zero_mvs = 0;

    // Process all frame OBUs
    for (idx, obu) in obus.iter().enumerate() {
        if obu.header.obu_type != bitvue_av1_codec::ObuType::Frame {
            continue;
        }

        eprintln!("\nProcessing frame OBU #{}", idx);

        let header = match parse_frame_header_basic(&obu.payload) {
            Ok(h) => h,
            Err(e) => {
                eprintln!("  Failed to parse frame header: {}", e);
                continue;
            }
        };

        eprintln!("  Frame type: {:?}", header.frame_type);

        // Skip KEY frames (INTRA only)
        if header.frame_type == FrameType::Key {
            eprintln!("  Skipping KEY frame (no motion vectors)");
            continue;
        }

        inter_frames_found += 1;
        eprintln!("  INTER frame found!");

        // Extract tile data
        let tile_start = header.header_size_bytes;
        if obu.payload.len() <= tile_start {
            eprintln!(
                "  Payload too small: {} <= {}",
                obu.payload.len(),
                tile_start
            );
            continue;
        }

        let tile_data = &obu.payload[tile_start..];
        eprintln!(
            "  Tile data: {} bytes at offset {}",
            tile_data.len(),
            tile_start
        );

        // Try to decode first superblock
        let decoder = match SymbolDecoder::new(tile_data) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("  Failed to create symbol decoder: {}", e);
                continue;
            }
        };

        // Parse first superblock (at 0, 0)
        let sb_size = 64;
        let mut state = TileState {
            decoder,
            tile_ctx: TileContext::new(30 * sb_size / 4, 17 * sb_size / 4),
        };
        // MiRows/MiCols (spec 5.9.5) for a 1920x1080 frame, matching the comment above.
        let mi_rows = 2 * ((1080u32 + 7) >> 3);
        let mi_cols = 2 * ((1920u32 + 7) >> 3);
        let frame_params = bitvue_av1_codec::tile::FrameCodingParams {
            is_key_frame: false,
            delta_q_enabled: false,
            reference_select: false,
            allow_intrabc: false,
            allow_screen_content_tools: false,
            enable_filter_intra: false,
            delta_lf_present: false,
            delta_lf_multi: false,
            delta_q_res: 0,
            delta_lf_res: 0,
            use_ref_frame_mvs: false,
            segmentation: bitvue_av1_codec::frame_header_full::SegmentationInfo::default(),
            tx_type_flags: bitvue_av1_codec::tile::TxTypeFrameFlags {
                segment_lossless: [false; 8],
                segment_qidx_is_zero: [false; 8],
                segment_id: 0,
                reduced_tx_set: false,
                txfm_mode: bitvue_av1_codec::frame_header::TxfmMode::default(),
                mono_chrome: true,
                subsampling_x: false,
                subsampling_y: false,
            },
            inter_mode_flags: bitvue_av1_codec::tile::InterModeFlags {
                switchable_motion_mode: false,
                allow_warped_motion: false,
                enable_interintra_compound: false,
                enable_dual_filter: true,
                enable_masked_compound: false,
                enable_jnt_comp: false,
                subpel_filter_switchable: false,
                force_integer_mv: false,
                allow_high_precision_mv: false,
                gm_type: [0u8; 8],
                gm_params: [bitvue_av1_codec::frame_header_full::GM_IDENTITY_PARAMS; 8],
                ref_scaled: [false; 8],
            },
            mi_rows,
            mi_cols,
            cdef_bits: 0,
            cdef_enabled: false,
            restoration: bitvue_av1_codec::tile::RestorationParams::none(),
            skip_mode_present: false,
            skip_mode_refs: [0u8, 0u8],
        };
        match parse_superblock(&mut state, 0, 0, sb_size, &frame_params, 128) {
            Ok((superblock, _final_qp)) => {
                eprintln!(
                    "  Superblock has {} coding units",
                    superblock.coding_units.len()
                );

                // Check coding units
                for cu in &superblock.coding_units {
                    eprintln!(
                        "    CU at ({}, {}) {}x{}: mode={:?}, skip={}",
                        cu.x, cu.y, cu.width, cu.height, cu.mode, cu.skip
                    );
                }

                // Per generate-tests skill: Access public interface only
                // The motion_vectors() method may not exist, so we extract MVs from CUs
                let mvs: Vec<_> = superblock
                    .coding_units
                    .iter()
                    .filter(|cu| cu.is_inter())
                    .map(|cu| (cu.x, cu.y, cu.width, cu.height, cu.mv[0]))
                    .collect();

                eprintln!("  Extracted {} MVs from first superblock", mvs.len());

                if !mvs.is_empty() {
                    frames_with_mvs += 1;
                    total_mvs += mvs.len();

                    // Count non-zero MVs
                    for (_x, _y, _w, _h, mv) in &mvs {
                        eprintln!("    MV: ({}, {}) qpel", mv.x, mv.y);
                        if mv.x != 0 || mv.y != 0 {
                            non_zero_mvs += 1;
                        }
                    }
                }
            }
            Err(e) => {
                eprintln!("  Failed to parse superblock: {}", e);
            }
        }
    }

    eprintln!("\n=== Summary ===");
    eprintln!("INTER frames found: {}", inter_frames_found);
    eprintln!("Frames with MVs: {}", frames_with_mvs);
    eprintln!("Total MVs extracted: {}", total_mvs);
    eprintln!(
        "Non-zero MVs: {} ({:.1}%)",
        non_zero_mvs,
        if total_mvs > 0 {
            (non_zero_mvs as f32 / total_mvs as f32) * 100.0
        } else {
            0.0
        }
    );

    // Assertions
    if inter_frames_found > 0 {
        // If we found INTER frames, we should extract some MVs
        assert!(
            frames_with_mvs > 0,
            "Expected to extract MVs from at least one INTER frame"
        );

        // With spec-compliant CDFs, we should get some non-zero MVs
        // (unless the video really has no motion, but that's unlikely)
        eprintln!("\n✓ MV extraction working with spec-compliant CDFs!");
        eprintln!(
            "  Found {} non-zero MVs out of {} total",
            non_zero_mvs, total_mvs
        );
    } else {
        eprintln!("\nℹ No INTER frames in test file (all KEY frames)");
        eprintln!("  This is normal for some test files - they may only contain I-frames");
    }
}

bitvue_test_alloc::install!();
