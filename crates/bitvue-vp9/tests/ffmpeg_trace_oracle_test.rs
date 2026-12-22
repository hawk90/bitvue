//! Every VP9 frame header of every VP9 clip in test_data against FFmpeg 9.1 `trace_headers`,
//! element by element (#1125).
//!
//! `tests/fixtures/<clip>.trace` is `scripts/vp9_trace_fixture.py <clip>` output. Every IVF
//! packet goes through `parse_vp9_with_state` with one `Vp9HeaderState` for the stream (the
//! stream path); the test-side writer (`common`, after FFmpeg's syntax template) writes each
//! parsed header back. Its trace must equal FFmpeg's line for line (bit position, element,
//! value) for uncompressed_header() and trailing_bits(), its bytes must equal the frame's first
//! bytes, and the parser's `uncompressed_header_bytes` must end where they end. A packet with a
//! superframe index is checked the same way: the index FFmpeg traces before the frames, written
//! from the parsed frame sizes, against the packet's last bytes.

bitvue_test_alloc::install!();

mod common;

use bitvue_vp9::{
    extract_frames, has_superframe_index, parse_vp9_with_state, superframe_index_elements,
    uncompressed_header_elements, ColorSpace, FrameHeader, FrameType, HeaderElement,
    InterpolationFilter, Vp9HeaderState,
};
use common::{
    first_trace_difference, ivf, ivf_packets, read_trace_fixture, tile_cols_bounds, write_frame,
    write_superframe_index, RefSlots, TraceBlock, TraceLine, W,
};

/// `bitvue_vp9::header_trace` elements as trace lines.
fn lines(elements: &[HeaderElement]) -> Vec<TraceLine> {
    elements
        .iter()
        .map(|e| (e.bit, e.name.clone(), e.value))
        .collect()
}

struct Clip {
    name: &'static str,
    data: &'static [u8],
    trace: &'static str,
    /// Frame headers and superframe indexes FFmpeg traced.
    counts: (usize, usize),
}

macro_rules! clip {
    ($name:literal, $counts:expr) => {
        Clip {
            name: $name,
            data: include_bytes!(concat!("../../../test_data/", $name, ".ivf")),
            trace: include_str!(concat!("fixtures/", $name, ".trace")),
            counts: $counts,
        }
    };
}

const CLIPS: [Clip; 4] = [
    clip!("sample_vp9", (60, 0)),
    clip!("vp9_libvpx_4160x16_tiles", (2, 0)),
    clip!("vp9_libvpx_576x32_resize", (6, 0)),
    clip!("vp9_test", (30, 0)),
];

/// Every packet of the IVF stream `data` checked against its FFmpeg blocks in `blocks`.
/// Returns the numbers of frame headers and superframe indexes checked.
fn check_stream(name: &str, data: &[u8], blocks: &[&TraceBlock]) -> (usize, usize) {
    let mut state = Vp9HeaderState::default();
    let mut refs = RefSlots::default();
    let mut counts = (0, 0);
    for (p, packet) in ivf_packets(data).into_iter().enumerate() {
        let ctx = format!("{name} packet {p}");
        let stream = parse_vp9_with_state(packet, &mut state).unwrap();
        let frames = extract_frames(packet).unwrap();
        assert_eq!(stream.frames.len(), frames.len(), "{ctx}: headers parsed");

        let index = blocks.iter().find(|b| b.packet == p && b.frame.is_none());
        if has_superframe_index(packet) {
            let block = index.unwrap_or_else(|| panic!("{ctx}: no FFmpeg superframe index"));
            let sfi = &stream.superframe_index;
            assert_eq!(usize::from(sfi.frame_count), sfi.frame_sizes.len(), "{ctx}");
            // bytes_per_framesize is not kept: the writer takes it from the marker byte.
            let marker = packet[packet.len() - 1];
            let mut w = W::new();
            write_superframe_index(&mut w, &sfi.frame_sizes, u32::from((marker >> 3) & 3) + 1);
            if let Some(d) = first_trace_difference(&w.log, &block.lines) {
                panic!("{ctx} superframe index: {d}");
            }
            let bytes = w.bytes();
            assert_eq!(
                bytes,
                packet[packet.len() - bytes.len()..],
                "{ctx}: index bytes"
            );
            // The library's element positions (the syntax tree's) are FFmpeg's too.
            let (start, elements) = superframe_index_elements(packet).unwrap();
            assert_eq!(start, packet.len() - bytes.len(), "{ctx}: index start");
            if let Some(d) = first_trace_difference(&lines(&elements), &block.lines) {
                panic!("{ctx} superframe index, header_trace: {d}");
            }
            counts.1 += 1;
        } else {
            assert!(index.is_none(), "{ctx}: FFmpeg traced a superframe index");
        }

        for (f, (h, payload)) in stream.frames.iter().zip(&stream.frame_payloads).enumerate() {
            let ctx = format!("{ctx} frame {f}");
            assert_eq!(payload.as_slice(), frames[f], "{ctx}: frame bytes");
            let block = blocks
                .iter()
                .find(|b| b.packet == p && b.frame == Some(f))
                .unwrap_or_else(|| panic!("{ctx}: no FFmpeg block"));
            let mut w = W::new();
            write_frame(&mut w, h, &mut refs);
            if let Some(d) = first_trace_difference(&w.log, &block.lines) {
                panic!("{ctx}: {d}");
            }
            let bytes = w.bytes();
            assert_eq!(bytes, payload[..bytes.len()], "{ctx}: header bytes");
            assert_eq!(
                h.uncompressed_header_bytes as usize,
                bytes.len(),
                "{ctx}: parser's uncompressed header end"
            );
            // The library's element positions (the syntax tree's) are FFmpeg's too, and end
            // where the header does.
            let elements = uncompressed_header_elements(h);
            if let Some(d) = first_trace_difference(&lines(&elements), &block.lines) {
                panic!("{ctx}: header_trace: {d}");
            }
            let end = elements.last().map_or(0, |e| e.bit + u64::from(e.bits));
            assert_eq!(end, 8 * bytes.len() as u64, "{ctx}: header_trace end");
            counts.0 += 1;
        }
    }
    assert_eq!(
        counts.0 + counts.1,
        blocks.len(),
        "{name}: every FFmpeg block"
    );
    counts
}

#[test]
fn every_header_of_every_clip_matches_ffmpeg_trace() {
    let mut failures = Vec::new();
    for clip in &CLIPS {
        let blocks = read_trace_fixture(clip.trace);
        let blocks: Vec<_> = blocks.iter().collect();
        match std::panic::catch_unwind(|| check_stream(clip.name, clip.data, &blocks)) {
            Ok(counts) => assert_eq!(counts, clip.counts, "{}", clip.name),
            Err(e) => failures.push(format!(
                "{}: {}",
                clip.name,
                e.downcast_ref::<String>()
                    .cloned()
                    .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_default()
            )),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// ---------------------------------------------------------------------------------------------
// Synthetic streams: the header syntax no clip in test_data has
// ---------------------------------------------------------------------------------------------
//
// `tests/fixtures/synthetic.trace` is FFmpeg 9.1's `trace_headers` of each stream below:
// `VP9_SYNTH_DIR=dir cargo test -p bitvue-vp9 --test ffmpeg_trace_oracle_test -- --ignored dump`,
// then `scripts/vp9_trace_fixture.py --label` per file, concatenated in `synthetic()` order.
// Each frame is its header followed by `header_size_in_bytes` + 3 filler bytes (FFmpeg reads
// no further than trailing_bits()).

const SYNTHETIC_TRACE: &str = include_str!("fixtures/synthetic.trace");

/// One IVF packet: a frame, or a superframe of several with its index sizes in `index_bytes`
/// bytes each.
struct Packet {
    frames: Vec<FrameHeader>,
    index_bytes: Option<u32>,
}

fn one(h: FrameHeader) -> Packet {
    Packet {
        frames: vec![h],
        index_bytes: None,
    }
}

/// A shown `profile` key frame of `width` x `height`, 4:2:0 BT.601 studio range at the
/// profile's lowest bit depth, no deltas, segmentation or extra tiles.
fn key(profile: u8, width: u32, height: u32) -> FrameHeader {
    FrameHeader {
        profile,
        frame_type: FrameType::Key,
        show_frame: true,
        width,
        height,
        render_width: width,
        render_height: height,
        refresh_frame_flags: 0xff,
        bit_depth: if profile >= 2 { 10 } else { 8 },
        color_space: ColorSpace::Bt601,
        subsampling_x: true,
        subsampling_y: true,
        tile_cols_log2: tile_cols_bounds(width).0 as u8,
        header_size_in_bytes: 4,
        quantization: bitvue_vp9::Quantization {
            base_q_idx: 60,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// A shown inter frame of `profile` taking its size from `found_ref` (`size` is that slot's) or
/// coding `size`, refreshing `refresh`, filter switchable.
fn inter(
    profile: u8,
    refs: [u8; 3],
    found_ref: Option<u8>,
    size: (u32, u32),
    refresh: u8,
) -> FrameHeader {
    FrameHeader {
        frame_type: FrameType::Inter,
        ref_frame_idx: refs,
        found_ref,
        refresh_frame_flags: refresh,
        interpolation_filter: InterpolationFilter::Switchable,
        ..key(profile, size.0, size.1)
    }
}

/// A hidden intra-only frame of `profile` (profile 0: no color_config(), 8-bit 4:2:0 BT.601).
fn intra_only(profile: u8, size: (u32, u32), refresh: u8) -> FrameHeader {
    FrameHeader {
        frame_type: FrameType::Inter,
        show_frame: false,
        intra_only: true,
        refresh_frame_flags: refresh,
        ..key(profile, size.0, size.1)
    }
}

fn show_existing(profile: u8, slot: u8) -> FrameHeader {
    FrameHeader {
        profile,
        show_existing_frame: true,
        frame_to_show_map_idx: slot,
        frame_type: FrameType::Inter,
        ..Default::default()
    }
}

/// The synthetic streams: name and packets.
fn synthetic() -> Vec<(&'static str, Vec<Packet>)> {
    // Profile 0: every loop filter / quantizer / segmentation element, render size, intra-only,
    // error resilient, every interpolation filter, tile_info() at both bounds, show-existing
    // frames alone and in superframes (2- and 4-byte frame sizes).
    let mut k = key(0, 1024, 64);
    (k.render_width, k.render_height) = (1000, 50);
    k.render_and_frame_size_different = true;
    (k.refresh_frame_context, k.frame_parallel_decoding_mode) = (false, false);
    k.frame_context_idx = 1;
    k.loop_filter = bitvue_vp9::LoopFilter {
        level: 40,
        sharpness: 5,
        mode_ref_delta_enabled: true,
        mode_ref_delta_update: true,
        ref_deltas: [5, 0, -63, 63],
        mode_deltas: [-7, 9],
        update_ref_delta: [true, false, true, true],
        update_mode_delta: [true, true],
    };
    k.quantization = bitvue_vp9::Quantization {
        base_q_idx: 100,
        delta_q_y_dc: -3,
        delta_q_uv_dc: 15,
        delta_q_uv_ac: -15,
        lossless: false,
    };
    let s = &mut k.segmentation;
    (
        s.enabled,
        s.update_map,
        s.update_data,
        s.abs_or_delta_update,
    ) = (true, true, true, true);
    s.tree_probs = [10, 255, 128, 1, 254, 255, 77];
    s.feature_enabled[0] = [true, true, false, false];
    s.feature_data[0] = [-255, 63, 0, 0];
    s.feature_enabled[1] = [false, false, true, true];
    s.feature_data[1] = [0, 0, 3, 0];
    s.feature_enabled[7] = [true; 4];
    s.feature_data[7] = [255, -63, 0, 0];
    (k.tile_cols_log2, k.tile_rows_log2, k.header_size_in_bytes) = (1, 1, 7);

    let mut io = intra_only(0, (352, 288), 0b0010_0100);
    io.reset_frame_context = 2;
    io.frame_context_idx = 2;
    io.loop_filter.mode_ref_delta_enabled = true;
    io.quantization = bitvue_vp9::Quantization {
        lossless: true,
        ..Default::default()
    };
    io.segmentation.enabled = true;
    io.tile_rows_log2 = 2;

    // found_ref[1] -> slot 5, the intra-only frame's size.
    let mut er = inter(0, [2, 5, 0], Some(1), (352, 288), 0b1000_0001);
    er.error_resilient_mode = true;
    er.ref_frame_sign_bias = [false, false, true, false];
    (er.render_width, er.render_height) = (320, 240);
    er.render_and_frame_size_different = true;
    er.interpolation_filter = InterpolationFilter::Bilinear;
    (er.refresh_frame_context, er.frame_parallel_decoding_mode) = (false, true);
    er.frame_context_idx = 3;
    er.quantization.base_q_idx = 200;
    er.quantization.delta_q_uv_ac = 1;
    let s = &mut er.segmentation;
    (s.enabled, s.update_map, s.temporal_update, s.update_data) = (true, true, true, true);
    s.pred_probs = [255, 3, 200];
    s.feature_enabled[3] = [true, true, false, false];
    s.feature_data[3] = [17, -1, 0, 0];
    s.feature_enabled[5] = [false, false, true, false];
    s.feature_data[5] = [0, 0, 2, 0];

    // Explicit size (no found_ref), tile_cols_log2 at its maximum (no closing 0).
    let mut ex = inter(0, [0, 7, 3], None, (1024, 64), 0b0000_0010);
    ex.ref_frame_sign_bias = [false, true, true, true];
    ex.reset_frame_context = 1;
    ex.frame_parallel_decoding_mode = false;
    ex.allow_high_precision_mv = true;
    ex.interpolation_filter = InterpolationFilter::EightTapSmooth;
    ex.loop_filter.mode_ref_delta_enabled = true;
    ex.loop_filter.mode_ref_delta_update = true;
    ex.tile_cols_log2 = 2;

    // Hidden inter frame (intra_only coded 0), found_ref[2] -> slot 3 (key frame size).
    let mut hidden = inter(0, [1, 2, 3], Some(2), (1024, 64), 0b0100_0000);
    hidden.show_frame = false;
    hidden.interpolation_filter = InterpolationFilter::EightTapSharp;
    let mut regular = inter(0, [6, 1, 2], Some(0), (1024, 64), 0b0000_1000);
    regular.interpolation_filter = InterpolationFilter::EightTap;
    let p0 = vec![
        one(k),
        one(io),
        one(er),
        one(ex),
        one(show_existing(0, 5)),
        Packet {
            frames: vec![hidden, show_existing(0, 6)],
            index_bytes: Some(2),
        },
        Packet {
            frames: vec![regular, show_existing(0, 1), show_existing(0, 7)],
            index_bytes: Some(4),
        },
    ];

    // Profile 1: 4:4:4 and 4:4:0 color_config() (subsampling, reserved_zero), an intra-only
    // frame with color_config(), sRGB.
    let mut k444 = key(1, 64, 64);
    (k444.color_space, k444.color_range) = (ColorSpace::Bt709, true);
    (k444.subsampling_x, k444.subsampling_y) = (false, false);
    let mut io440 = intra_only(1, (48, 32), 0b0000_0010);
    io440.color_space = ColorSpace::Smpte170;
    (io440.subsampling_x, io440.subsampling_y) = (false, true);
    let mut rgb = key(1, 64, 64);
    (rgb.color_space, rgb.color_range) = (ColorSpace::Srgb, true);
    (rgb.subsampling_x, rgb.subsampling_y) = (false, false);
    let p1 = vec![
        one(k444),
        one(io440),
        one(inter(1, [1, 0, 0], Some(0), (48, 32), 0b0000_0001)),
        one(rgb),
    ];

    // Profile 2: 10- and 12-bit (ten_or_twelve_bit) on a key and an intra-only frame.
    let mut k10 = key(2, 96, 32);
    k10.color_space = ColorSpace::Bt2020;
    let mut io12 = intra_only(2, (96, 32), 0b0000_0100);
    (io12.bit_depth, io12.color_space, io12.color_range) = (12, ColorSpace::Bt709, true);
    let p2 = vec![
        one(k10),
        one(io12),
        one(inter(2, [2, 0, 1], Some(0), (96, 32), 0b0000_0001)),
    ];

    // Profile 3: reserved_zero after the profile bits, 12-bit sRGB, 10-bit 4:2:2, a
    // show-existing frame of two bytes.
    let mut rgb12 = key(3, 32, 32);
    (rgb12.bit_depth, rgb12.color_space, rgb12.color_range) = (12, ColorSpace::Srgb, true);
    (rgb12.subsampling_x, rgb12.subsampling_y) = (false, false);
    let mut k422 = key(3, 32, 32);
    (k422.color_space, k422.color_range) = (ColorSpace::Smpte240, true);
    k422.subsampling_y = false;
    let p3 = vec![one(rgb12), one(k422), one(show_existing(3, 4))];

    vec![
        ("synth_p0_features", p0),
        ("synth_p1_444", p1),
        ("synth_p2_high_bitdepth", p2),
        ("synth_p3_rgb_422", p3),
    ]
}

/// The IVF stream of `packets`.
fn synthetic_stream(packets: &[Packet]) -> Vec<u8> {
    let mut refs = RefSlots::default();
    let mut out = Vec::new();
    for p in packets {
        let mut data = Vec::new();
        let mut sizes = Vec::new();
        for h in &p.frames {
            let mut w = W::new();
            write_frame(&mut w, h, &mut refs);
            let mut frame = w.bytes();
            if !h.show_existing_frame {
                frame.extend(vec![0x5a; usize::from(h.header_size_in_bytes) + 3]);
            }
            sizes.push(frame.len() as u32);
            data.extend(frame);
        }
        match p.index_bytes {
            Some(n) => {
                let mut w = W::new();
                write_superframe_index(&mut w, &sizes, n);
                data.extend(w.bytes());
            }
            None => assert_eq!(p.frames.len(), 1),
        }
        out.push(data);
    }
    ivf(&out, 64, 64)
}

/// Writes the synthetic streams to `$VP9_SYNTH_DIR/<name>.ivf` for FFmpeg.
#[test]
#[ignore = "fixture generator: VP9_SYNTH_DIR=dir"]
fn dump() {
    let dir = std::env::var("VP9_SYNTH_DIR").expect("VP9_SYNTH_DIR");
    for (name, packets) in synthetic() {
        std::fs::write(format!("{dir}/{name}.ivf"), synthetic_stream(&packets)).unwrap();
    }
}

/// The synthetic streams are committed as `tests/fixtures/<name>.ivf` (the streams FFmpeg traced
/// for `synthetic.trace`, read by other crates' tests: `bitvue-indexer`'s VP9 adapter): they are
/// what `synthetic()` writes, byte for byte.
#[test]
fn committed_synthetic_streams_are_the_generated_ones() {
    for (name, packets) in synthetic() {
        let path = format!("{}/tests/fixtures/{name}.ivf", env!("CARGO_MANIFEST_DIR"));
        let committed = std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        assert!(committed == synthetic_stream(&packets), "{name}");
    }
}

/// The synthetic streams through `parse_vp9_with_state` against FFmpeg like the clips.
#[test]
fn synthetic_streams_match_ffmpeg_trace() {
    let blocks = read_trace_fixture(SYNTHETIC_TRACE);
    for (name, packets) in synthetic() {
        let data = synthetic_stream(&packets);
        let mine: Vec<_> = blocks.iter().filter(|b| b.label == name).collect();
        let frames = packets.iter().map(|p| p.frames.len()).sum();
        let indexes = packets.iter().filter(|p| p.index_bytes.is_some()).count();
        assert_eq!(
            check_stream(name, &data, &mine),
            (frames, indexes),
            "{name}"
        );
    }
    let names: Vec<_> = synthetic().iter().map(|c| c.0).collect();
    assert!(blocks.iter().all(|b| names.contains(&b.label.as_str())));
}

/// Loop filter deltas and segmentation features persist from frame to frame until coded again
/// (spec 7.2); key, intra-only and error resilient frames start from setup_past_independence()
/// (deltas 1, 0, -1, -1 / 0, 0, no features). They read as 0 / disabled on every frame that
/// did not code them, so the QP overlay dropped a segment's AltQ on such frames (#1125).
#[test]
fn deltas_and_segment_features_persist_until_coded_or_reset() {
    let frames = synthetic().swap_remove(0).1;
    // The profile-0 key frame codes ref deltas 0, 2, 3 and both mode deltas, and segment
    // features of segments 0, 1, 7 (absolute).
    let k = &frames[0].frames[0];
    let mut later = inter(0, [0, 1, 2], Some(0), (1024, 64), 0b0000_0001);
    later.loop_filter.mode_ref_delta_enabled = true;
    later.segmentation.enabled = true;
    let mut update_one = later.clone();
    update_one.loop_filter.mode_ref_delta_update = true;
    update_one.loop_filter.update_ref_delta[1] = true;
    update_one.loop_filter.ref_deltas[1] = -9;
    let mut recode = later.clone();
    let s = &mut recode.segmentation;
    s.update_data = true;
    s.feature_enabled[2] = [false, true, false, false];
    s.feature_data[2] = [0, -4, 0, 0];
    let mut resilient = later.clone();
    resilient.error_resilient_mode = true;
    resilient.frame_parallel_decoding_mode = true;
    resilient.refresh_frame_context = false;
    let stream = synthetic_stream(&[
        one(k.clone()),
        one(later.clone()),
        one(update_one),
        one(recode),
        one(later.clone()),
        one(resilient),
        one(later),
    ]);
    let mut state = Vp9HeaderState::default();
    let h: Vec<FrameHeader> = ivf_packets(&stream)
        .into_iter()
        .map(|p| {
            parse_vp9_with_state(p, &mut state)
                .unwrap()
                .frames
                .remove(0)
        })
        .collect();
    let lf = |i: usize| (h[i].loop_filter.ref_deltas, h[i].loop_filter.mode_deltas);
    let seg = |i: usize| {
        let s = &h[i].segmentation;
        (s.abs_or_delta_update, s.feature_enabled, s.feature_data)
    };
    // The key frame: coded 5, -63, 63 over the default 0 for LAST.
    assert_eq!(lf(0), ([5, 0, -63, 63], [-7, 9]));
    assert_eq!(lf(1), lf(0));
    assert_eq!(seg(1), seg(0));
    assert_eq!(seg(1).2[0], [-255, 63, 0, 0]);
    // Only LAST is coded.
    assert_eq!(lf(2), ([5, -9, -63, 63], [-7, 9]));
    assert_eq!(lf(3), lf(2));
    // segmentation_update_data codes every feature again: only segment 2 is left, as a delta.
    let mut want = ([[false; 4]; 8], [[0i16; 4]; 8]);
    (want.0[2], want.1[2]) = ([false, true, false, false], [0, -4, 0, 0]);
    assert_eq!(seg(3), (false, want.0, want.1));
    assert_eq!(seg(4), seg(3));
    // Error resilient: setup_past_independence(), and the frame after it inherits that.
    assert_eq!(lf(5), ([1, 0, -1, -1], [0, 0]));
    assert_eq!(seg(5), (false, [[false; 4]; 8], [[0; 4]; 8]));
    assert_eq!((lf(6), seg(6)), (lf(5), seg(5)));
}
