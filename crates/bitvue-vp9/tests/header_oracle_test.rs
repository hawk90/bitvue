//! VP9 uncompressed header fields against the spec (VP9 Bitstream Specification v0.6) and FFmpeg.
//!
//! Expected values are constants taken from `ffmpeg -c copy -bsf:v trace_headers` (FFmpeg 9.1,
//! `cbs_vp9`) and `ffprobe -show_entries frame=width,height` on the clips in `test_data/`.
//!
//! tile_info() (spec 6.2.14, 7.2): `tile_cols_log2` starts at `minLog2TileCols` and reads
//! `increment_tile_cols_log2` only while it is below `maxLog2TileCols`, both derived from
//! `Sb64Cols` (9.3, calc_min_log2_tile_cols / calc_max_log2_tile_cols). One bit too many or too
//! few shifts every later field, so `header_size_in_bytes` (the field right after) is the check.

use bitvue_vp9::{
    parse_frame_header, parse_frame_header_with_state, parse_vp9_with_state, ColorSpace,
    InterpolationFilter, Vp9HeaderState,
};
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

// ─── #849: frame_size_with_refs() and state carried across frames ──────────────

/// header_size_in_bytes of every frame, from `trace_headers` (one frame per IVF packet).
const SAMPLE_VP9_HEADER_SIZES: [u16; 60] = [
    191, 72, 6, 10, 11, 8, 7, 15, 14, 5, 48, 17, 14, 10, 3, 7, 7, 5, 3, 7, 34, 17, 17, 3, 3, 3, 7,
    3, 3, 10, 42, 19, 10, 8, 3, 3, 3, 3, 3, 9, 33, 17, 9, 3, 6, 3, 3, 7, 3, 3, 22, 9, 15, 3, 5, 3,
    3, 3, 3, 8,
];
const VP9_TEST_HEADER_SIZES: [u16; 30] = [
    188, 13, 9, 5, 17, 3, 9, 3, 5, 5, 5, 3, 5, 8, 5, 5, 3, 3, 3, 3, 5, 3, 3, 3, 9, 7, 3, 3, 7, 3,
];

/// One clip parsed in stream order with the state threaded through every packet.
fn parse_clip(clip: &str) -> Vec<bitvue_vp9::FrameHeader> {
    let mut state = Vp9HeaderState::default();
    ivf_packets(clip)
        .iter()
        .flat_map(|p| parse_vp9_with_state(p, &mut state).unwrap().frames)
        .collect()
}

/// Per frame (width, height, tile_cols_log2, header_size_in_bytes): frame sizes from
/// `ffprobe -show_entries frame=width,height`, the rest from `trace_headers`. Frame 3 codes 288x16
/// on an inter frame (found_ref 0 0 0) and refreshes slot 0; frames 4 and 5 take it from slot 0.
const RESIZE_FRAMES: [(u32, u32, u8, u16); 6] = [
    (576, 32, 1, 120),
    (576, 32, 1, 20),
    (576, 32, 1, 6),
    (288, 16, 0, 3),
    (288, 16, 0, 3),
    (288, 16, 0, 3),
];

#[test]
fn resize_clip_inherits_reference_sizes() {
    let frames = parse_clip("vp9_libvpx_576x32_resize.ivf");
    let got: Vec<_> = frames
        .iter()
        .map(|h| (h.width, h.height, h.tile_cols_log2, h.header_size_in_bytes))
        .collect();
    assert_eq!(got, RESIZE_FRAMES);
    for h in &frames {
        assert_eq!((h.render_width, h.render_height), (h.width, h.height));
    }
}

#[test]
fn every_frame_of_real_clips_matches_ffmpeg() {
    let cases: [(&str, u32, u32, &[u16]); 2] = [
        ("sample_vp9.ivf", 352, 288, &SAMPLE_VP9_HEADER_SIZES),
        ("vp9_test.ivf", 320, 240, &VP9_TEST_HEADER_SIZES),
    ];
    for (clip, width, height, sizes) in cases {
        let frames = parse_clip(clip);
        assert_eq!(frames.len(), sizes.len(), "{clip}");
        for (i, (h, &size)) in frames.iter().zip(sizes).enumerate() {
            assert_eq!((h.width, h.height), (width, height), "{clip} frame {i}");
            assert_eq!(
                (h.render_width, h.render_height),
                (width, height),
                "{clip} frame {i}"
            );
            assert_eq!(
                (h.tile_cols_log2, h.tile_rows_log2),
                (0, 0),
                "{clip} frame {i}"
            );
            assert_eq!(h.header_size_in_bytes, size, "{clip} frame {i}");
        }
    }
    let frames = parse_clip("vp9_libvpx_4160x16_tiles.ivf");
    let got: Vec<_> = frames
        .iter()
        .map(|h| (h.width, h.height, h.tile_cols_log2, h.header_size_in_bytes))
        .collect();
    assert_eq!(got, [(4160, 16, 4, 128), (4160, 16, 4, 15)]);
}

/// vp9_test.ivf is profile 1 sRGB 4:4:4 (ffprobe `gbrp`): color_config() is on the key frame
/// only, the inter frames keep it (spec 7.2: BitDepth, color_space and subsampling persist).
#[test]
fn inter_frames_keep_the_color_config() {
    for (i, h) in parse_clip("vp9_test.ivf").iter().enumerate() {
        assert_eq!(h.color_space, ColorSpace::Srgb, "frame {i}");
        assert_eq!(
            (h.subsampling_x, h.subsampling_y),
            (false, false),
            "frame {i}"
        );
        assert!(h.color_range, "frame {i}");
        assert_eq!(h.bit_depth, 8, "frame {i}");
    }
}

/// Common tail after the frame-type-specific part: no error resilience, loop filter, quant,
/// segmentation off, tile_info for `width`, then header_size_in_bytes.
fn header_tail(w: &mut BitWriter, width: u32) {
    w.flag(true).flag(false).u(2, 0); // refresh_frame_context, frame_parallel, context idx
    w.u(6, 10).u(3, 0).flag(false);
    w.u(8, 60).flag(false).flag(false).flag(false);
    w.flag(false);
    let sb64 = sb64_cols(width);
    write_tile_info(w, width, spec_min_log2(sb64), 0);
    w.u(16, HEADER_SIZE);
}

/// Profile-0 key frame (refreshes every slot).
fn key(width: u32, height: u32) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.u(2, 2).u(1, 0).u(1, 0);
    w.flag(false).flag(false).flag(true).flag(false);
    w.u(24, 0x49_83_42);
    w.u(3, 2).flag(true); // BT.709, full range
    w.u(16, u64::from(width - 1))
        .u(16, u64::from(height - 1))
        .flag(false);
    header_tail(&mut w, width);
    w.finish()
}

/// Hidden profile-0 intra-only frame of `width` x `height` refreshing `refresh`.
fn intra_only(width: u32, height: u32, refresh: u8) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.u(2, 2).u(1, 0).u(1, 0);
    w.flag(false).flag(true).flag(false).flag(false); // show_existing, inter, hidden, !error_res
    w.flag(true).u(2, 0); // intra_only, reset_frame_context
    w.u(24, 0x49_83_42);
    w.u(8, u64::from(refresh));
    w.u(16, u64::from(width - 1))
        .u(16, u64::from(height - 1))
        .flag(false);
    header_tail(&mut w, width);
    w.finish()
}

/// Inter frame: `found` is the index of the first set found_ref (None = explicit `size`).
fn inter(refs: [u8; 3], found: Option<usize>, size: (u32, u32), refresh: u8) -> Vec<u8> {
    inter_with_filter(refs, found, size, refresh, None)
}

/// Inter frame with `filter` = None (is_filter_switchable 1) or Some(raw_interpolation_filter).
fn inter_with_filter(
    refs: [u8; 3],
    found: Option<usize>,
    size: (u32, u32),
    refresh: u8,
    filter: Option<u64>,
) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.u(2, 2).u(1, 0).u(1, 0);
    w.flag(false).flag(true).flag(true).flag(false); // show_existing, inter, shown, !error_res
    w.u(2, 0); // reset_frame_context
    w.u(8, u64::from(refresh));
    for r in refs {
        w.u(3, u64::from(r)).flag(false);
    }
    match found {
        Some(i) => {
            for _ in 0..i {
                w.flag(false);
            }
            w.flag(true);
        }
        None => {
            w.flag(false).flag(false).flag(false);
            w.u(16, u64::from(size.0 - 1)).u(16, u64::from(size.1 - 1));
        }
    }
    w.flag(false); // render_and_frame_size_different
    w.flag(false); // allow_high_precision_mv
    match filter {
        None => w.flag(true),                 // is_filter_switchable
        Some(raw) => w.flag(false).u(2, raw), // raw_interpolation_filter
    };
    header_tail(&mut w, size.0);
    w.finish()
}

fn show_existing(slot: u8) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.u(2, 2).u(1, 0).u(1, 0).flag(true).u(3, u64::from(slot));
    w.finish()
}

/// Slot bookkeeping (spec 8.10): a key frame writes every slot, other frames the bits of
/// refresh_frame_flags, show_existing_frame none; found_ref[i] takes ref_frame_idx[i]'s slot.
#[test]
fn reference_slots_follow_refresh_frame_flags() {
    let mut st = Vp9HeaderState::default();
    let mut parse = |data: &[u8]| parse_frame_header_with_state(data, &mut st).unwrap();

    let h = parse(&key(1000, 40));
    assert_eq!((h.width, h.height), (1000, 40));
    // Intra-only 130x24 into slots 2 and 5 only.
    let h = parse(&intra_only(130, 24, 0b0010_0100));
    assert_eq!(
        (h.width, h.height, h.refresh_frame_flags),
        (130, 24, 0b0010_0100)
    );

    // found_ref[1] -> ref_frame_idx[1] = slot 5 (intra-only size); tile_info then uses 130 wide.
    let h = parse(&inter([0, 5, 1], Some(1), (130, 24), 0));
    assert_eq!(
        (h.width, h.height, h.header_size_in_bytes),
        (130, 24, HEADER_SIZE as u16)
    );
    assert_eq!((h.render_width, h.render_height), (130, 24));
    // found_ref[0] -> slot 0, untouched since the key frame (1000 wide: Sb64Cols 16, maxLog2 2).
    let h = parse(&inter([0, 5, 1], Some(0), (1000, 40), 0));
    assert_eq!(
        (h.width, h.height, h.header_size_in_bytes),
        (1000, 40, HEADER_SIZE as u16)
    );
    // found_ref[2] -> slot 2.
    let h = parse(&inter([7, 6, 2], Some(2), (130, 24), 0));
    assert_eq!((h.width, h.height), (130, 24));

    // show_existing_frame shows slot 5's picture and writes no slot.
    let h = parse(&show_existing(5));
    assert_eq!((h.width, h.height, h.refresh_frame_flags), (130, 24, 0));
    assert_eq!((h.render_width, h.render_height), (130, 24));

    // Explicit 600x50 into slot 7 only.
    let h = parse(&inter([0, 0, 0], None, (600, 50), 0b1000_0000));
    assert_eq!((h.width, h.height), (600, 50));
    let h = parse(&inter([7, 0, 0], Some(0), (600, 50), 0));
    assert_eq!((h.width, h.height), (600, 50));
    let h = parse(&inter([6, 0, 0], Some(0), (1000, 40), 0));
    assert_eq!((h.width, h.height), (1000, 40));

    // A key frame overwrites all eight slots.
    parse(&key(64, 64));
    for slot in 0..8 {
        let h = parse(&inter([slot, 0, 0], Some(0), (64, 64), 0));
        assert_eq!((h.width, h.height), (64, 64), "slot {slot}");
    }
    assert_eq!(st.ref_frame_size(3), Some((64, 64)));
}

/// Inter frames between two color configs: each keeps the last key / intra-only frame's.
#[test]
fn inter_frame_takes_color_config_from_last_intra_frame() {
    let mut st = Vp9HeaderState::default();
    parse_frame_header_with_state(&key(64, 64), &mut st).unwrap();
    let h =
        parse_frame_header_with_state(&inter([0, 0, 0], Some(0), (64, 64), 0), &mut st).unwrap();
    assert_eq!((h.color_space, h.color_range), (ColorSpace::Bt709, true));
    // Profile-0 intra-only frames imply BT.601 4:2:0 8-bit (spec 6.2, intra_only branch).
    parse_frame_header_with_state(&intra_only(64, 64, 1), &mut st).unwrap();
    let h =
        parse_frame_header_with_state(&inter([0, 0, 0], Some(0), (64, 64), 0), &mut st).unwrap();
    assert_eq!(h.color_space, ColorSpace::Bt601);
    // show_existing_frame shows a slot with the color config that slot was coded with: slot 1
    // still holds the key frame (BT.709), slot 0 the intra-only frame (BT.601).
    let h = parse_frame_header_with_state(&show_existing(1), &mut st).unwrap();
    assert_eq!((h.color_space, h.color_range), (ColorSpace::Bt709, true));
    let h = parse_frame_header_with_state(&show_existing(0), &mut st).unwrap();
    assert_eq!(h.color_space, ColorSpace::Bt601);
}

/// A header that fails to parse leaves the state as it was.
#[test]
fn failed_header_leaves_state_untouched() {
    let mut st = Vp9HeaderState::default();
    parse_frame_header_with_state(&key(64, 64), &mut st).unwrap();
    let before = st.clone();
    let mut bad = key(128, 128);
    bad.truncate(8);
    assert!(parse_frame_header_with_state(&bad, &mut st).is_err());
    assert_eq!(st, before);
}

/// Without state (`parse_frame_header`) a found_ref size is unknown and stays 0.
#[test]
fn stateless_parse_has_no_reference_sizes() {
    let h = parse_frame_header(&inter([0, 0, 0], Some(0), (64, 64), 0)).unwrap();
    assert_eq!((h.width, h.height), (0, 0));
    assert_eq!(Vp9HeaderState::default().ref_frame_size(0), None);
}

// ─── #921: read_interpolation_filter() ─────────────────────────────────────────

/// literal_to_type (spec 6.2 read_interpolation_filter / 7.2; libvpx `literal_to_filter`):
/// the 2-bit literal is not the filter type, 0 is the smooth filter and 1 the regular one.
const LITERAL_TO_TYPE: [InterpolationFilter; 4] = [
    InterpolationFilter::EightTapSmooth,
    InterpolationFilter::EightTap,
    InterpolationFilter::EightTapSharp,
    InterpolationFilter::Bilinear,
];

#[test]
fn interpolation_filter_literal_to_type() {
    let mut st = Vp9HeaderState::default();
    parse_frame_header_with_state(&key(64, 64), &mut st).unwrap();
    for (raw, want) in LITERAL_TO_TYPE.into_iter().enumerate() {
        let data = inter_with_filter([0, 0, 0], Some(0), (64, 64), 0, Some(raw as u64));
        let h = parse_frame_header_with_state(&data, &mut st).unwrap();
        assert_eq!(h.interpolation_filter, want, "literal {raw}");
        // The two filter bits are consumed: the next field still lines up.
        assert_eq!(
            u64::from(h.header_size_in_bytes),
            HEADER_SIZE,
            "literal {raw}"
        );
    }
    let data = inter_with_filter([0, 0, 0], Some(0), (64, 64), 0, None);
    let h = parse_frame_header_with_state(&data, &mut st).unwrap();
    assert_eq!(h.interpolation_filter, InterpolationFilter::Switchable);
}

/// Inter frames of the real clips, from `trace_headers` (`is_filter_switchable`,
/// `raw_interpolation_filter_type`): 'S' switchable, '0'..'3' the literal. Frame 0 is the key frame.
const CLIP_FILTERS: [(&str, &str); 4] = [
    (
        "sample_vp9.ivf",
        "S1SSSSSSSSSSSSSSSSS1SSSSSSSSS1SSSSSSSSS1SSSSSSSSS1SSSSSSSSS",
    ),
    ("vp9_test.ivf", "S1SSS111SSS11111111S111110000"),
    ("vp9_libvpx_576x32_resize.ivf", "SS1S1"),
    ("vp9_libvpx_4160x16_tiles.ivf", "S"),
];

#[test]
fn interpolation_filter_matches_ffmpeg() {
    for (clip, filters) in CLIP_FILTERS {
        let frames = parse_clip(clip);
        assert_eq!(frames.len(), filters.len() + 1, "{clip}");
        for (i, (h, c)) in frames[1..].iter().zip(filters.chars()).enumerate() {
            let want = match c {
                'S' => InterpolationFilter::Switchable,
                d => LITERAL_TO_TYPE[d.to_digit(10).unwrap() as usize],
            };
            assert_eq!(h.interpolation_filter, want, "{clip} frame {}", i + 1);
        }
    }
}

bitvue_test_alloc::install!();

/// show_existing_frame (#1125): nothing is coded, so the header is no key frame (it was
/// reported as one, counted by `key_frames()` and typed KEY by `bitvue extract`), keeps the
/// slot it shows and ends after frame_to_show_map_idx: 1 byte, 2 for profile 3 (reserved_zero).
#[test]
fn show_existing_frame_is_no_key_frame_and_ends_after_its_slot() {
    let mut st = Vp9HeaderState::default();
    parse_frame_header_with_state(&key(64, 48), &mut st).unwrap();
    let h = parse_frame_header_with_state(&show_existing(6), &mut st).unwrap();
    assert!(h.show_existing_frame && h.show_frame && !h.is_key_frame());
    assert_eq!(
        (h.frame_to_show_map_idx, h.uncompressed_header_bytes),
        (6, 1)
    );
    assert_eq!((h.width, h.height, h.refresh_frame_flags), (64, 48, 0));
    // Profile 3: frame_marker, profile bits, reserved_zero, show_existing_frame, slot = 9 bits.
    let mut w = BitWriter::default();
    w.u(2, 2).u(1, 1).u(1, 1).u(1, 0).flag(true).u(3, 2);
    let h = parse_frame_header(&w.finish()).unwrap();
    assert_eq!(
        (
            h.profile,
            h.frame_to_show_map_idx,
            h.uncompressed_header_bytes
        ),
        (3, 2, 2)
    );
    assert!(!h.is_key_frame());
    let stream = parse_vp9_with_state(&show_existing(6), &mut st).unwrap();
    assert!(stream.key_frames().is_empty());
    let tree = bitvue_vp9::syntax::build_syntax_tree(&stream);
    assert!(format!("{tree:?}").contains("Show existing frame, slot 6 (64x48)"));
}
