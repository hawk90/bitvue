//! VP9 uncompressed header fields against the spec (VP9 Bitstream Specification v0.6) and FFmpeg.
//!
//! Expected values are constants taken from `ffmpeg -c copy -bsf:v trace_headers` (FFmpeg 9.1,
//! `cbs_vp9`) and `ffprobe -show_entries frame=width,height` on the clips in `test_data/`.
//!
//! tile_info() (spec 6.2.14, 7.2): `tile_cols_log2` starts at `minLog2TileCols` and reads
//! `increment_tile_cols_log2` only while it is below `maxLog2TileCols`, both derived from
//! `Sb64Cols` (9.3, calc_min_log2_tile_cols / calc_max_log2_tile_cols). One bit too many or too
//! few shifts every later field, so `header_size_in_bytes` (the field right after) is the check.

use bitvue_vp9::parse_frame_header;
use proptest::prelude::*;

/// IVF packets (32-byte file header, 12-byte frame headers).
fn ivf_packets(name: &str) -> Vec<Vec<u8>> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../test_data")
        .join(name);
    let data = std::fs::read(path).unwrap();
    let mut pos = 32;
    let mut out = Vec::new();
    while pos + 12 <= data.len() {
        let size = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
        out.push(data[pos + 12..pos + 12 + size].to_vec());
        pos += 12 + size;
    }
    out
}

// ─── Spec model ────────────────────────────────────────────────────────────────

const MIN_TILE_WIDTH_B64: u32 = 4;
const MAX_TILE_WIDTH_B64: u32 = 64;

/// Sb64Cols = (MiCols + 7) >> 3, MiCols = (FrameWidth + 7) >> 3 (spec 7.2, compute_image_size).
fn sb64_cols(width: u32) -> u32 {
    (width.div_ceil(8) + 7) >> 3
}

/// calc_min_log2_tile_cols (spec 9.3).
fn spec_min_log2(sb64: u32) -> u32 {
    let mut min_log2 = 0;
    while (MAX_TILE_WIDTH_B64 << min_log2) < sb64 {
        min_log2 += 1;
    }
    min_log2
}

/// calc_max_log2_tile_cols (spec 9.3).
fn spec_max_log2(sb64: u32) -> u32 {
    let mut max_log2 = 1;
    while (sb64 >> max_log2) >= MIN_TILE_WIDTH_B64 {
        max_log2 += 1;
    }
    max_log2 - 1
}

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

/// Sentinel written to header_size_in_bytes, the field right after tile_info().
const HEADER_SIZE: u64 = 0xA5C3;

/// tile_info() as the spec writes it for `tile_cols_log2`.
fn write_tile_info(w: &mut BitWriter, width: u32, tile_cols_log2: u32, tile_rows_log2: u32) {
    let sb64 = sb64_cols(width);
    let (min, max) = (spec_min_log2(sb64), spec_max_log2(sb64));
    assert!((min..=max).contains(&tile_cols_log2));
    for _ in min..tile_cols_log2 {
        w.flag(true); // increment_tile_cols_log2
    }
    if tile_cols_log2 < max {
        w.flag(false);
    }
    w.flag(tile_rows_log2 > 0);
    if tile_rows_log2 > 0 {
        w.flag(tile_rows_log2 > 1);
    }
}

/// Profile-0 key frame `width` x 16 with the given tile layout.
fn key_frame(width: u32, tile_cols_log2: u32, tile_rows_log2: u32) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.u(2, 2).u(1, 0).u(1, 0); // frame_marker, profile 0
    w.flag(false).flag(false).flag(true).flag(false); // show_existing, key, show, !error_res
    w.u(24, 0x49_83_42);
    w.u(3, 1).flag(false); // color_space BT.601, studio range
    w.u(16, u64::from(width - 1)).u(16, 15).flag(false); // frame size, render size same
    w.flag(true).flag(false).u(2, 0); // refresh_frame_context, frame_parallel, context idx
    w.u(6, 10).u(3, 0).flag(false); // loop filter level, sharpness, no deltas
    w.u(8, 60).flag(false).flag(false).flag(false); // base_q_idx, no delta_q
    w.flag(false); // segmentation_enabled
    write_tile_info(&mut w, width, tile_cols_log2, tile_rows_log2);
    w.u(16, HEADER_SIZE);
    w.finish()
}

// ─── #848: tile_info() ─────────────────────────────────────────────────────────

/// Widths at every Sb64Cols where minLog2 or maxLog2 steps: (width, minLog2, maxLog2), spec 9.3.
const TILE_BOUNDS: &[(u32, u32, u32)] = &[
    (1, 0, 0),
    (64, 0, 0),
    (65, 0, 0),
    (128, 0, 0),
    (129, 0, 0),
    (256, 0, 0),
    (448, 0, 0),
    (449, 0, 1),
    (512, 0, 1),
    (960, 0, 1),
    (961, 0, 2),
    (1024, 0, 2),
    (2048, 0, 3),
    (4096, 0, 4),
    (4097, 1, 4),
    (4160, 1, 4),
    (8192, 1, 5),
    (8193, 2, 5),
    (16384, 2, 6),
];

#[test]
fn tile_bounds_table_is_the_spec_model() {
    for &(width, min, max) in TILE_BOUNDS {
        let sb64 = sb64_cols(width);
        assert_eq!(
            (spec_min_log2(sb64), spec_max_log2(sb64)),
            (min, max),
            "{width}"
        );
    }
}

#[test]
fn tile_cols_log2_every_legal_value_at_width_bounds() {
    for &(width, min, max) in TILE_BOUNDS {
        for log2 in min..=max {
            for rows in 0..=2 {
                let h = parse_frame_header(&key_frame(width, log2, rows)).unwrap();
                assert_eq!(
                    (
                        h.width,
                        u32::from(h.tile_cols_log2),
                        u32::from(h.tile_rows_log2)
                    ),
                    (width, log2, rows),
                    "width {width}"
                );
                assert_eq!(
                    u64::from(h.header_size_in_bytes),
                    HEADER_SIZE,
                    "width {width} log2 {log2}"
                );
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 512, failure_persistence: None, ..ProptestConfig::default() })]

    /// Any width and any legal tile_cols_log2 round-trips and leaves the next field aligned.
    #[test]
    fn tile_info_matches_spec_model(width in 1u32..=16384, pick in any::<u32>(), rows in 0u32..=2) {
        let sb64 = sb64_cols(width);
        let (min, max) = (spec_min_log2(sb64), spec_max_log2(sb64));
        let log2 = min + pick % (max - min + 1);
        let h = parse_frame_header(&key_frame(width, log2, rows)).unwrap();
        prop_assert_eq!(u32::from(h.tile_cols_log2), log2);
        prop_assert_eq!(u32::from(h.tile_rows_log2), rows);
        prop_assert_eq!(u64::from(h.header_size_in_bytes), HEADER_SIZE);
    }
}

/// Key frames of real clips: (clip, width, height, tile_cols_log2, header_size_in_bytes), from
/// `trace_headers`. 352 wide (Sb64Cols 6, maxLog2 0) read a bit too many and reported 382 (#848).
const KEY_FRAMES: &[(&str, u32, u32, u8, u16)] = &[
    ("sample_vp9.ivf", 352, 288, 0, 191),
    ("vp9_test.ivf", 320, 240, 0, 188),
    ("vp9_libvpx_576x32_resize.ivf", 576, 32, 1, 120),
    // Sb64Cols 65: minLog2 1, maxLog2 4, three increment bits and no terminating 0.
    ("vp9_libvpx_4160x16_tiles.ivf", 4160, 16, 4, 128),
];

#[test]
fn key_frame_tile_info_matches_ffmpeg() {
    for &(clip, width, height, tile_cols_log2, header_size) in KEY_FRAMES {
        let h = parse_frame_header(&ivf_packets(clip)[0]).unwrap();
        assert!(h.is_key_frame(), "{clip}");
        assert_eq!(
            (h.width, h.height, h.tile_cols_log2, h.tile_rows_log2),
            (width, height, tile_cols_log2, 0),
            "{clip}"
        );
        assert_eq!(h.header_size_in_bytes, header_size, "{clip}");
    }
}

bitvue_test_alloc::install!();
