//! Segmentation feature values read per the VP9 spec (#813).
//!
//! segmentation_params(): for each segment i and feature j, `feature_enabled` f(1); when set,
//! `feature_value` f(segmentation_feature_bits[j]) and, only when segmentation_feature_signed[j],
//! `feature_sign` f(1).
//!
//! | j | feature   | bits | signed | range      |
//! |---|-----------|------|--------|------------|
//! | 0 | AltQ      | 8    | yes    | -255..=255 |
//! | 1 | AltLF     | 6    | yes    | -63..=63   |
//! | 2 | RefFrame  | 2    | no     | 0..=3      |
//! | 3 | Skip      | 0    | no     | 0          |
//!
//! Headers are built bit by bit so every test controls exactly which value reaches the parser.

use bitvue_vp9::{extract_qp_grid, parse_frame_header, parse_vp9, FrameHeader};
use proptest::prelude::*;

#[derive(Default)]
struct BitWriter {
    bits: Vec<bool>,
}

impl BitWriter {
    fn u(&mut self, n: u32, v: u64) -> &mut Self {
        for i in (0..n).rev() {
            self.bits.push((v >> i) & 1 == 1);
        }
        self
    }

    fn flag(&mut self, b: bool) -> &mut Self {
        self.bits.push(b);
        self
    }

    fn finish(&mut self) -> Vec<u8> {
        while !self.bits.len().is_multiple_of(8) {
            self.bits.push(false);
        }
        self.bits
            .chunks(8)
            .map(|c| c.iter().fold(0u8, |acc, &b| (acc << 1) | b as u8))
            .collect()
    }
}

/// A feature as written to the bitstream: magnitude and sign bit (sign only for signed features).
#[derive(Clone, Copy, Debug)]
struct Feature {
    magnitude: u64,
    negative: bool,
}

const BITS: [u32; 4] = [8, 6, 2, 0];
const SIGNED: [bool; 4] = [true, true, false, false];
/// Sentinel written to header_size_in_bytes, the field right after tile_info().
const HEADER_SIZE: u64 = 0xA5C3;

type Features = [[Option<Feature>; 4]; 8];

/// 64x64 profile-0 key frame with segmentation_update_data and the given features.
fn key_frame(base_q: u64, abs_or_delta: bool, features: &Features) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.u(2, 2).u(1, 0).u(1, 0); // frame_marker, profile 0
    w.flag(false).flag(false).flag(true).flag(false); // show_existing, key, show, !error_res
    w.u(24, 0x49_83_42);
    w.u(3, 1).flag(false); // color_space BT.601, studio range
    w.u(16, 63).u(16, 63).flag(false); // 64x64, render size same
    w.flag(true).flag(false).u(2, 0); // refresh_frame_context, frame_parallel, context idx
    w.u(6, 10).u(3, 0).flag(false); // loop filter level, sharpness, no deltas
    w.u(8, base_q).flag(false).flag(false).flag(false); // base_q_idx, no delta_q
                                                        // segmentation_params
    w.flag(true).flag(false).flag(true).flag(abs_or_delta); // enabled, !update_map, update_data
    for seg in features {
        for (j, f) in seg.iter().enumerate() {
            w.flag(f.is_some());
            if let Some(f) = f {
                w.u(BITS[j], f.magnitude);
                if SIGNED[j] {
                    w.flag(f.negative);
                }
            }
        }
    }
    // tile_info for 64 wide: no tile column bits, tile_rows_log2 = 0
    w.flag(false);
    w.u(16, HEADER_SIZE);
    w.finish()
}

fn expected(j: usize, f: Feature) -> i16 {
    let m = f.magnitude as i16;
    if SIGNED[j] && f.negative {
        -m
    } else {
        m
    }
}

fn one_feature(j: usize, magnitude: u64, negative: bool) -> Features {
    let mut fs: Features = [[None; 4]; 8];
    fs[3][j] = Some(Feature {
        magnitude,
        negative,
    });
    fs
}

fn parse(base_q: u64, abs: bool, fs: &Features) -> FrameHeader {
    parse_frame_header(&key_frame(base_q, abs, fs)).unwrap()
}

#[test]
fn alt_q_full_8_bit_magnitude_with_sign() {
    // 128..=255 became negative i8 values; 0x80 with sign overflowed `-(-128i8)`.
    for m in [0, 1, 63, 64, 127, 128, 129, 200, 254, 255] {
        for neg in [false, true] {
            let h = parse(100, false, &one_feature(0, m, neg));
            let want = if neg { -(m as i16) } else { m as i16 };
            assert_eq!(
                h.segmentation.feature_data[3][0], want,
                "AltQ {m} sign {neg}"
            );
            assert!(h.segmentation.feature_enabled[3][0]);
            assert_eq!(
                h.header_size_in_bytes as u64, HEADER_SIZE,
                "alignment after AltQ {m}"
            );
        }
    }
}

#[test]
fn alt_lf_full_6_bit_magnitude_with_sign() {
    for m in [0, 1, 31, 32, 62, 63] {
        for neg in [false, true] {
            let h = parse(100, false, &one_feature(1, m, neg));
            let want = if neg { -(m as i16) } else { m as i16 };
            assert_eq!(
                h.segmentation.feature_data[3][1], want,
                "AltLF {m} sign {neg}"
            );
            assert_eq!(h.header_size_in_bytes as u64, HEADER_SIZE);
        }
    }
}

#[test]
fn ref_frame_is_unsigned_two_bits() {
    // No sign bit follows the 2-bit reference frame value; reading one shifted every later field.
    for m in 0..=3 {
        let h = parse(100, false, &one_feature(2, m, false));
        assert_eq!(h.segmentation.feature_data[3][2], m as i16);
        assert_eq!(
            h.header_size_in_bytes as u64, HEADER_SIZE,
            "alignment after RefFrame {m}"
        );
    }
}

#[test]
fn skip_reads_no_value_bits() {
    let h = parse(100, false, &one_feature(3, 0, false));
    assert!(h.segmentation.feature_enabled[3][3]);
    assert_eq!(h.segmentation.feature_data[3][3], 0);
    assert_eq!(h.header_size_in_bytes as u64, HEADER_SIZE);
}

#[test]
fn every_feature_of_every_segment_at_extremes_keeps_alignment() {
    let mut fs: Features = [[None; 4]; 8];
    for (i, seg) in fs.iter_mut().enumerate() {
        let neg = i % 2 == 1;
        seg[0] = Some(Feature {
            magnitude: 255,
            negative: neg,
        });
        seg[1] = Some(Feature {
            magnitude: 63,
            negative: neg,
        });
        seg[2] = Some(Feature {
            magnitude: 3,
            negative: false,
        });
        seg[3] = Some(Feature {
            magnitude: 0,
            negative: false,
        });
    }
    let h = parse(0, true, &fs);
    for (i, row) in h.segmentation.feature_data.iter().enumerate() {
        let s = if i % 2 == 1 { -1 } else { 1 };
        assert_eq!(*row, [255 * s, 63 * s, 3, 0], "segment {i}");
    }
    assert!(h.segmentation.abs_or_delta_update);
    assert_eq!(h.header_size_in_bytes as u64, HEADER_SIZE);
}

#[test]
fn truncated_feature_value_is_an_error_not_a_panic() {
    let data = key_frame(100, false, &one_feature(0, 0x80, true));
    // Cut inside segmentation_params at every length.
    for len in 0..data.len() - 2 {
        let _ = parse_frame_header(&data[..len]);
    }
}

#[test]
fn qp_grid_clamps_alt_q_extremes() {
    // Every segment gets the same AltQ, so the qindex does not depend on the segment ids (tile
    // data, not decoded) and the grid is known.
    let all = |m: u64, neg: bool| {
        let mut fs: Features = [[None; 4]; 8];
        for seg in fs.iter_mut() {
            seg[0] = Some(Feature {
                magnitude: m,
                negative: neg,
            });
        }
        fs
    };
    for (base, abs, m, neg, want) in [
        (255, false, 255, false, 255), // 510 clamped
        (0, false, 255, true, 0),      // -255 clamped
        (100, false, 128, true, 0),    // -28 clamped (old: -(-128) overflow)
        (100, false, 128, false, 228), // old: -128 delta -> 0
        (100, true, 200, false, 200),  // absolute
        (100, true, 200, true, 0),     // absolute, negative clamped
    ] {
        let h = parse(base, abs, &all(m, neg));
        let grid = extract_qp_grid(&h).unwrap();
        assert!(
            grid.qp.iter().all(|&q| q == want),
            "base {base} abs {abs} AltQ {m} neg {neg}: {:?}",
            grid.qp
        );
    }
}

#[test]
fn test_data_clips_still_parse() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
    for name in ["sample_vp9.ivf", "vp9_test.ivf"] {
        let data = std::fs::read(root.join(name)).unwrap();
        // IVF: 32-byte file header, then 12-byte frame headers.
        let mut pos = 32;
        let mut parsed = 0;
        while pos + 12 <= data.len() {
            let size = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
            let frame = &data[pos + 12..(pos + 12 + size).min(data.len())];
            let stream = parse_vp9(frame).unwrap();
            for h in &stream.frames {
                for row in &h.segmentation.feature_data {
                    assert!((-255..=255).contains(&row[0]) && (-63..=63).contains(&row[1]));
                    assert!((0..=3).contains(&row[2]) && row[3] == 0);
                }
            }
            parsed += stream.frames.len();
            pos += 12 + size;
        }
        assert!(parsed > 0, "{name}: no frames");
    }
}

fn feature_strategy(j: usize) -> impl Strategy<Value = Option<Feature>> {
    let max = (1u64 << BITS[j]) - 1;
    proptest::option::of(
        (0..=max, any::<bool>()).prop_map(move |(magnitude, negative)| Feature {
            magnitude,
            negative: negative && SIGNED[j],
        }),
    )
}

fn features_strategy() -> impl Strategy<Value = Features> {
    proptest::array::uniform8(
        (
            feature_strategy(0),
            feature_strategy(1),
            feature_strategy(2),
            feature_strategy(3),
        )
            .prop_map(|(a, b, c, d)| [a, b, c, d]),
    )
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 512, failure_persistence: None, ..ProptestConfig::default() })]

    /// Every feature value round-trips against the spec model, and later fields stay aligned.
    #[test]
    fn features_match_spec_model(fs in features_strategy(), abs in any::<bool>(), base in 0u64..=255) {
        let h = parse(base, abs, &fs);
        for (i, seg) in fs.iter().enumerate() {
            for (j, f) in seg.iter().enumerate() {
                prop_assert_eq!(h.segmentation.feature_enabled[i][j], f.is_some());
                let want = f.map_or(0, |f| expected(j, f));
                prop_assert_eq!(h.segmentation.feature_data[i][j], want, "seg {} feature {}", i, j);
            }
        }
        prop_assert_eq!(h.header_size_in_bytes as u64, HEADER_SIZE);
        // Segment ids are tile data: the qindex is known only when all segments share it.
        let grid = extract_qp_grid(&h).unwrap();
        let q0 = grid.qp[0];
        prop_assert!(grid.qp.iter().all(|&q| q == q0));
        prop_assert!(q0 == bitvue_engine::qp_heatmap::QP_MISSING || (0..=255).contains(&q0));
    }

    /// Arbitrary bytes never panic, and accepted segmentation values stay in spec range.
    #[test]
    fn arbitrary_bytes_never_panic(data in proptest::collection::vec(any::<u8>(), 0..96)) {
        if let Ok(h) = parse_frame_header(&data) {
            for row in &h.segmentation.feature_data {
                prop_assert!((-255..=255).contains(&row[0]) && (-63..=63).contains(&row[1]));
                prop_assert!((0..=3).contains(&row[2]) && row[3] == 0);
            }
            let _ = extract_qp_grid(&h);
        }
    }

    /// Flipping bits inside a valid header with segmentation never panics.
    #[test]
    fn mutated_header_never_panics(fs in features_strategy(), flips in proptest::collection::vec(any::<usize>(), 1..8)) {
        let mut data = key_frame(100, false, &fs);
        let n = data.len() * 8;
        for f in flips {
            let b = f % n;
            data[b / 8] ^= 0x80 >> (b % 8);
        }
        if let Ok(h) = parse_frame_header(&data) {
            let _ = extract_qp_grid(&h);
        }
    }
}

bitvue_test_alloc::install!();
