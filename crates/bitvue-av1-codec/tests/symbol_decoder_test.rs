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
//! Symbol Decoder Integration Tests
//!
//! Tests the arithmetic decoder and CDF-based symbol reading
//! with both synthetic and real AV1 bitstream data.

use bitvue_av1_codec::{ArithmeticDecoder, CdfContext, SymbolDecoder};

#[test]
fn test_symbol_decoder_creation() {
    // Create decoder with minimal valid data (16+ bits for initial value)
    let data = vec![0x80, 0x00, 0xFF, 0xFF];
    let decoder = SymbolDecoder::new(&data);

    assert!(decoder.is_ok(), "Should create decoder successfully");

    let decoder = decoder.unwrap();
    assert_eq!(
        decoder.decoder.range, 0x8000,
        "Range should be initialized to 0x8000"
    );
    // Note: value is a 64-bit window on 64-bit systems
    // The first byte (0x80) is shifted left by 55 bits (EC_WIN_SIZE - cnt - 24)
    // So value will be much larger than 0x8000. The test just checks it's initialized.
    assert_ne!(
        decoder.decoder.value, 0,
        "Value should be initialized (not zero)"
    );
}

/// Partition reads of every block size inside the frame are adaptive reads of that size's CDF:
/// the same symbols, decoder state and adapted CDFs as reading the CDFs directly.
#[test]
fn test_symbol_decoder_read_partition() {
    let data = vec![0x80, 0x00, 0xFF, 0xFF, 0xAA, 0xBB, 0xCC, 0xDD];
    let mut decoder = SymbolDecoder::new(&data).expect("Failed to create decoder");
    let mut reference = SymbolDecoder::new(&data).expect("Failed to create decoder");
    for (i, log2) in [6u8, 5, 4, 3, 7, 6].into_iter().enumerate() {
        let ctx = (i % 4) as u8;
        let got = decoder.read_partition(log2, ctx, true, true).unwrap();
        let cdf = reference.cdf_context.get_partition_cdf_mut(log2, ctx);
        let n_symbols = cdf.len() - 1;
        let want = reference.decoder.read_symbol_adaptive(cdf).unwrap();
        assert_eq!(got, want, "read {i}, 2^{log2}");
        assert!(usize::from(got) < n_symbols);
        assert_eq!(decoder.decoder.range, reference.decoder.range);
        assert_eq!(decoder.decoder.value, reference.decoder.value);
        assert_eq!(
            decoder.cdf_context.get_partition_cdf_mut(log2, ctx),
            reference.cdf_context.get_partition_cdf_mut(log2, ctx)
        );
    }
}

/// Three reads of a uniform 4-symbol CDF (descending layout: `[24576, 16384, 8192, 0]` then the
/// count) give the symbols dav1d's decoder gives for these bytes (`tests/msac_differential.rs`
/// checks the decoder against dav1d's on any input; these values pin one case).
#[test]
fn test_arithmetic_decoder_read_symbol() {
    let data = vec![0x80, 0x00, 0x12, 0x34, 0x56, 0x78];
    let mut decoder = ArithmeticDecoder::new(&data).expect("Failed to create decoder");
    let cdf = vec![24576u16, 16384, 8192, 0, 0];
    let got: Vec<u8> = (0..3).map(|_| decoder.read_symbol(&cdf).unwrap()).collect();
    assert_eq!(got, [2, 0, 0]);
    assert_eq!(
        (decoder.range, decoder.cnt, decoder.value as u64),
        (32784, 27, 0x7e0d_b975_30ff_ffc0)
    );
}

#[test]
fn test_cdf_context_block_sizes() {
    let mut context = CdfContext::new();

    // Test different block sizes. `block_size_log2=7` (128x128) has only 8 real symbols (no
    // HORZ_4/VERT_4 -- see `CdfContext::partition_cdfs`' doc), unlike 16x16..64x64's 10.
    let test_cases = vec![
        (2, 2),  // 4x4: 1 symbol + count slot (never actually read)
        (3, 5),  // 8x8: 4 symbols + count slot
        (4, 11), // 16x16: 10 symbols + count slot
        (5, 11), // 32x32: 10 symbols + count slot
        (6, 11), // 64x64: 10 symbols + count slot
        (7, 9),  // 128x128: 8 symbols + count slot
    ];

    for (block_size_log2, expected_len) in test_cases {
        let cdf = context.get_partition_cdf_mut(block_size_log2, 0);
        assert_eq!(
            cdf.len(),
            expected_len,
            "Block size 2^{} should have {} CDF entries",
            block_size_log2,
            expected_len
        );

        // Verify CDF properties -- real spec/rav1d descending convention (see
        // `bitvue_av1_codec::symbol::cdf::to_descending`'s doc): `cdf[0]` is the interval start
        // (<=32768, not a fixed constant), the last *real* symbol entry is 0, and the trailing
        // slot is the adaptation count (starts at 0, not part of the probability curve).
        assert!(cdf[0] <= 32768, "CDF should start at or below 32768");
        assert_eq!(
            cdf[cdf.len() - 2],
            0,
            "last real CDF entry should be 0 (descending convention)"
        );
        assert_eq!(
            cdf[cdf.len() - 1],
            0,
            "trailing adaptation-count slot should start at 0"
        );

        // Verify monotonically non-increasing (descending convention)
        for i in 1..cdf.len() - 1 {
            assert!(
                cdf[i] <= cdf[i - 1],
                "CDF should be monotonically non-increasing at index {}",
                i
            );
        }

        println!(
            "✅ Block size 2^{}: CDF length {}",
            block_size_log2,
            cdf.len()
        );
    }
}

/// #1085: aomenc `--cdf-update-mode=0` sets `disable_cdf_update` on every frame, so no symbol
/// read may adapt a CDF (spec 8.2.6). The decoder adapts anyway, and both tiles end away from
/// where the spec puts their padding. The clip is kept out of `test_data/` (whose clips every
/// oracle table lists) and was made with FFmpeg 9.1 + aomenc 3.15.3:
/// `ffmpeg -f lavfi -i testsrc2=size=64x64:rate=10 -frames:v 2 -pix_fmt yuv420p s.y4m`,
/// `aomenc --ivf --limit=2 --cdf-update-mode=0 --cpu-used=6 -o av1_aomenc_no_cdf_update.ivf s.y4m`
/// (SHA-256 `8cc8b8252afbafb2b7f6149c67a494db15e07fd0c2d0c600187e4cff3f4b65dc`).
#[test]
#[ignore = "#1085"]
fn frames_with_disable_cdf_update_decode_to_the_end_of_their_tiles() {
    use bitvue_av1_codec::overlay_extraction::{frame_provenance, Provenance, StreamAnalyzer};
    let clip = include_bytes!("fixtures/av1_aomenc_no_cdf_update.ivf");
    let mut analyzer = StreamAnalyzer::new(clip).unwrap();
    assert_eq!(analyzer.frame_count(), 2);
    for i in 0..2 {
        let frame = analyzer.analyze(i).unwrap();
        assert_eq!(frame_provenance(&frame), Provenance::Verified, "frame {i}");
    }
}

bitvue_test_alloc::install!();
