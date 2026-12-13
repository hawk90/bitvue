//! Edge cases of the AV1 frame header parsers (#783), on the frame headers of the committed AV1
//! clips read the way the sidecar reads them (`parse_frame_header_full_for_layer`, the sequence
//! header of the clip, the reference-slot state threaded from the first frame): truncation, bit
//! flips, bytes after the header, and arbitrary payloads under arbitrary sequence headers.

use bitvue_av1_codec::frame_header_full::{
    parse_frame_header_full_for_layer, thread_ref_state_before, RefFrameState,
};
use bitvue_av1_codec::ivf::{parse_ivf_frames, IvfFrame};
use bitvue_av1_codec::overlay_extraction::find_sequence_header;
use bitvue_av1_codec::{
    parse_all_obus, parse_frame_header_basic, FrameHeader, FrameType, ObuType, PacketHeaders,
    SequenceHeader,
};
use proptest::prelude::*;

/// The clips whose headers between them reach every section of the parser: tiles, film grain
/// (luma only, with chroma, from luma), global motion, segmentation, delta Q / LF, superres,
/// render size, decoder model, screen content and intra block copy, monochrome, 4:2:2 / 4:4:4,
/// 128x128 superblocks, loop restoration, and the three encoders.
const CLIPS: [&str; 22] = [
    "av1_aomenc_testsrc2.ivf",
    "av1_aomenc_tiles5.ivf",
    "av1_aomenc_tilegroups.ivf",
    "av1_aomenc_filmgrain.ivf",
    "av1_aomenc_filmgrain_cfl.ivf",
    "av1_aomenc_filmgrain_luma.ivf",
    "av1_aomenc_globalmotion.ivf",
    "av1_aomenc_deltaq_segmentation.ivf",
    "av1_aomenc_delta_lf.ivf",
    "av1_aomenc_lossless_segq_mixed.ivf",
    "av1_aomenc_superres_random.ivf",
    "av1_aomenc_33x17_render.ivf",
    "av1_aomenc_decoder_model.ivf",
    "av1_aomenc_intrabc_glyphs.ivf",
    "av1_aomenc_256x144_mono.ivf",
    "av1_aomenc_352x288_mono_lr.ivf",
    "av1_aomenc_128x128_422_sb128.ivf",
    "av1_aomenc_128x128_444_sb128.ivf",
    "av1_aomenc_skipmode_palette.ivf",
    "av1_libaom_activemap_cyclic_refresh.ivf",
    "av1_rav1e_testsrc2.ivf",
    "av1_svtav1_testsrc2.ivf",
];

fn clip_frames(clip: &str) -> (SequenceHeader, Vec<IvfFrame>) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../test_data")
        .join(clip);
    let data = std::fs::read(path).unwrap();
    let (_, frames) = parse_ivf_frames(&data).unwrap();
    let seq = find_sequence_header(&frames).unwrap().1;
    (seq, frames)
}

/// One frame header of a clip as the parser meets it.
struct Case {
    at: String,
    payload: Vec<u8>,
    layer: (u8, u8),
    /// The reference-slot state before this header.
    state: RefFrameState,
    /// What the parser made of it.
    header: FrameHeader,
}

/// Every frame header of `clip` in decode order, with the state each one is parsed under.
fn cases(clip: &str) -> (SequenceHeader, Vec<Case>) {
    let (seq, frames) = clip_frames(clip);
    let mut state = RefFrameState::new();
    let mut out = Vec::new();
    for (i, frame) in frames.iter().enumerate() {
        for obu in parse_all_obus(&frame.data).unwrap() {
            if !matches!(obu.header.obu_type, ObuType::Frame | ObuType::FrameHeader) {
                continue;
            }
            let before = state.clone();
            let layer = (obu.header.temporal_id, obu.header.spatial_id);
            let header =
                parse_frame_header_full_for_layer(&obu.payload, &seq, &mut state, layer.0, layer.1)
                    .unwrap_or_else(|e| panic!("{clip} packet {i}: {e}"));
            out.push(Case {
                at: format!("{clip} packet {i}"),
                payload: obu.payload.to_vec(),
                layer,
                state: before,
                header,
            });
        }
    }
    (seq, out)
}

fn parse(
    payload: &[u8],
    seq: &SequenceHeader,
    state: &RefFrameState,
    layer: (u8, u8),
) -> (Result<FrameHeader, String>, RefFrameState) {
    let mut state = state.clone();
    let out = parse_frame_header_full_for_layer(payload, seq, &mut state, layer.0, layer.1)
        .map_err(|e| e.to_string());
    (out, state)
}

/// A payload cut anywhere before the last byte the header reads is an error, and cut right after
/// it reads the same header as the whole payload: the header reads every byte it claims and
/// nothing after them. Neither leaves the reference state changed when it fails.
#[test]
fn every_cut_before_the_headers_end_is_an_error_and_a_cut_after_it_changes_nothing() {
    let mut checked = 0;
    for clip in CLIPS {
        let (seq, cases) = cases(clip);
        for c in &cases {
            let end = c.header.header_size_bits.div_ceil(8) as usize;
            assert!(end <= c.payload.len(), "{}", c.at);
            for cut in 0..end {
                let (out, state) = parse(&c.payload[..cut], &seq, &c.state, c.layer);
                assert!(out.is_err(), "{}: cut at {cut} of {end} bytes parsed", c.at);
                assert_eq!(format!("{state:?}"), format!("{:?}", c.state), "{}", c.at);
            }
            let (whole, after) = parse(&c.payload, &seq, &c.state, c.layer);
            let (cut, after_cut) = parse(&c.payload[..end], &seq, &c.state, c.layer);
            assert_eq!(format!("{cut:?}"), format!("{whole:?}"), "{}", c.at);
            assert_eq!(format!("{after_cut:?}"), format!("{after:?}"), "{}", c.at);
            checked += 1;
        }
    }
    assert!(checked > 200, "{checked}");
}

/// Metamorphic: inverting every bit after the header (the tile data of a Frame OBU, the trailing
/// bits of a Frame Header OBU) leaves the header and the state it leaves behind as they were.
#[test]
fn the_bytes_after_the_header_do_not_change_it() {
    for clip in CLIPS {
        let (seq, cases) = cases(clip);
        for c in &cases {
            let bits = c.header.header_size_bits as usize;
            let mut flipped = c.payload.clone();
            for bit in bits..flipped.len() * 8 {
                flipped[bit / 8] ^= 0x80 >> (bit % 8);
            }
            let (whole, after) = parse(&c.payload, &seq, &c.state, c.layer);
            let (other, after_other) = parse(&flipped, &seq, &c.state, c.layer);
            assert_eq!(format!("{other:?}"), format!("{whole:?}"), "{}", c.at);
            assert_eq!(format!("{after_other:?}"), format!("{after:?}"), "{}", c.at);
        }
    }
}

/// Error injection: any single bit of any header flipped. The parser never panics, a header it
/// still accepts ends within the payload, and a header it rejects leaves the state untouched.
#[test]
fn a_flipped_header_bit_never_panics_or_reads_past_the_payload() {
    let (mut accepted, mut rejected) = (0, 0);
    for clip in CLIPS {
        let (seq, cases) = cases(clip);
        for c in cases.iter().take(12) {
            for bit in 0..c.header.header_size_bits as usize {
                let mut payload = c.payload.clone();
                payload[bit / 8] ^= 0x80 >> (bit % 8);
                match parse(&payload, &seq, &c.state, c.layer) {
                    (Ok(h), _) => {
                        accepted += 1;
                        assert!(h.header_size_bits <= payload.len() as u64 * 8, "{}", c.at);
                    }
                    (Err(_), state) => {
                        rejected += 1;
                        assert_eq!(format!("{state:?}"), format!("{:?}", c.state), "{}", c.at);
                    }
                }
            }
        }
    }
    assert!(accepted > 1000 && rejected > 100, "{accepted} {rejected}");
}

/// The basic parser, which guesses the layout without a sequence header, on the same payloads cut
/// at every byte: it never panics, never reports a header longer than its input, and an error
/// only ever comes from an input too short for the elements it reads first.
#[test]
fn the_basic_parser_survives_every_cut_of_every_header() {
    for clip in CLIPS {
        let (_, cases) = cases(clip);
        for c in cases.iter().take(12) {
            for cut in 0..=c.payload.len().min(64) {
                if let Ok(h) = parse_frame_header_basic(&c.payload[..cut]) {
                    assert!(h.header_size_bits <= cut as u64 * 8, "{} cut {cut}", c.at);
                    assert!(h.header_size_bytes <= cut, "{} cut {cut}", c.at);
                } else {
                    assert!(cut < 2, "{} cut {cut}", c.at);
                }
            }
        }
    }
}

#[test]
fn an_empty_payload_is_an_error_for_both_parsers() {
    let (seq, _) = clip_frames("av1_aomenc_testsrc2.ivf");
    let mut state = RefFrameState::new();
    assert!(parse_frame_header_full_for_layer(&[], &seq, &mut state, 0, 0).is_err());
    assert!(parse_frame_header_basic(&[]).is_err());
}

/// `thread_ref_state_before` refuses a packet without a frame header instead of skipping it: the
/// state it would return would miss that packet's refresh.
#[test]
fn threading_through_a_packet_without_a_frame_header_is_an_error() {
    let (seq, mut frames) = clip_frames("av1_aomenc_testsrc2.ivf");
    assert!(thread_ref_state_before(&frames, &seq, 3).is_ok());
    frames[1].data = vec![0x12, 0x00]; // a temporal delimiter alone
    let err = thread_ref_state_before(&frames, &seq, 3).unwrap_err();
    assert!(
        err.to_string().contains("no Frame/FrameHeader OBU"),
        "{err}"
    );
    // Packets from `frame_index` on are not read.
    assert!(thread_ref_state_before(&frames, &seq, 1).is_ok());
}

/// `apply_refresh` writes the order hint into exactly the slots whose flag bit is set.
#[test]
fn apply_refresh_updates_only_the_flagged_slots() {
    let mut state = RefFrameState::new();
    state.apply_refresh(0b1000_0101, 9);
    assert_eq!(state.ref_order_hint(), &[9, 0, 9, 0, 0, 0, 0, 9]);
    state.apply_refresh(0, 4);
    assert_eq!(state.ref_order_hint(), &[9, 0, 9, 0, 0, 0, 0, 9]);
    state.apply_refresh(0xFF, 4);
    assert_eq!(state.ref_order_hint(), &[4; 8]);
}

/// #1078: spec 5.9.11 starts the loop filter deltas from `setup_past_independence`'s defaults (no
/// primary reference frame) or from the primary reference's saved ones; only the deltas the frame
/// codes replace them. The key frame of `av1_aomenc_filmgrain.ivf` codes `loop_filter_delta_enabled = 1` and
/// `loop_filter_delta_update = 0`, so its deltas are the defaults.
#[test]
#[ignore = "#1078"]
fn uncoded_loop_filter_deltas_start_from_the_spec_defaults() {
    let (_, cases) = cases("av1_aomenc_filmgrain.ivf");
    let key = &cases[0].header;
    assert!(key.frame_type == FrameType::Key && key.loop_filter.delta_enabled);
    assert_eq!(key.loop_filter.ref_deltas, [1, 0, 0, 0, -1, 0, -1, -1]);
    assert_eq!(key.loop_filter.mode_deltas, [0, 0]);
}

/// What #1078's frame reads as today: every uncoded delta 0. Delete with the fix.
#[test]
fn uncoded_loop_filter_deltas_read_as_zero_until_1078_is_fixed() {
    let (_, cases) = cases("av1_aomenc_filmgrain.ivf");
    let key = &cases[0].header;
    assert!(key.loop_filter.delta_enabled);
    assert_eq!(key.loop_filter.ref_deltas, [0; 8]);
}

/// The headers `PacketHeaders` gives for a clip are the ones `cases` reads one OBU at a time:
/// the cases above test the sidecar's path, not a look-alike.
#[test]
fn the_cases_are_what_packet_headers_reads() {
    for clip in CLIPS {
        let (_, frames) = clip_frames(clip);
        let mut packets = PacketHeaders::new();
        let ours: Vec<String> = frames
            .iter()
            .flat_map(|f| packets.read(&f.data).unwrap())
            .map(|h| format!("{h:?}"))
            .collect();
        let (_, cases) = cases(clip);
        let theirs: Vec<String> = cases.iter().map(|c| format!("{:?}", c.header)).collect();
        assert_eq!(ours, theirs, "{clip}");
    }
}

/// A sequence header a real stream could carry: the decoder-model clip's, with the flags that
/// steer the frame header set from `bits` (every field within its coded range).
fn varied_sequence(base: &SequenceHeader, bits: u32, widths: (u8, u8, u8)) -> SequenceHeader {
    let on = |i: u32| bits >> i & 1 == 1;
    let mut seq = base.clone();
    seq.reduced_still_picture_header = on(0);
    seq.frame_id_numbers_present = on(1);
    seq.additional_frame_id_length_minus_1 = on(1).then_some(widths.0 % 8);
    seq.delta_frame_id_length_minus_2 = on(1).then_some(widths.1 % 16);
    seq.enable_order_hint = on(2);
    seq.order_hint_bits_minus_1 = on(2).then_some(widths.2 % 8);
    seq.seq_force_screen_content_tools = (bits >> 3 & 3).min(2) as u8;
    seq.seq_force_integer_mv = (bits >> 5 & 3).min(2) as u8;
    seq.enable_superres = on(7);
    seq.enable_cdef = on(8);
    seq.enable_restoration = on(9);
    seq.use_128x128_superblock = on(10);
    seq.enable_warped_motion = on(11);
    seq.enable_ref_frame_mvs = on(12);
    seq.film_grain_params_present = on(13);
    seq.frame_width_bits_minus_1 = widths.0 % 16;
    seq.frame_height_bits_minus_1 = widths.1 % 16;
    seq.color_config.mono_chrome = on(14);
    seq.color_config.num_planes = if on(14) { 1 } else { 3 };
    seq.color_config.separate_uv_delta_q = on(15);
    seq.color_config.subsampling_x = on(16);
    seq.color_config.subsampling_y = on(16) && on(17);
    if on(18) {
        seq.decoder_model_info = None;
        seq.timing_info = None;
    }
    if let Some(timing) = seq.timing_info.as_mut() {
        timing.equal_picture_interval = on(19);
    }
    for op in &mut seq.operating_points {
        op.idc = if on(20) { 0x0103 } else { 0 };
    }
    seq
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Arbitrary bytes under an arbitrary sequence header and a reference state taken from a real
    /// stream: never a panic, the same answer twice, an accepted header ends within the payload,
    /// a rejected one leaves the state alone, and the header's own bytes alone read the same.
    #[test]
    fn arbitrary_payloads_under_arbitrary_sequence_headers(
        payload in proptest::collection::vec(any::<u8>(), 0..48),
        flags in any::<u32>(),
        widths in any::<(u8, u8, u8)>(),
        threaded in 0usize..6,
        layer in (0u8..8, 0u8..4),
    ) {
        let (base, frames) = clip_frames("av1_aomenc_decoder_model.ivf");
        let seq = varied_sequence(&base, flags, widths);
        let (_, real) = clip_frames("av1_aomenc_globalmotion.ivf");
        let real_seq = find_sequence_header(&real).unwrap().1;
        let state = thread_ref_state_before(&real, &real_seq, threaded).unwrap();
        drop(frames);

        let (out, after) = parse(&payload, &seq, &state, layer);
        let (again, after_again) = parse(&payload, &seq, &state, layer);
        prop_assert_eq!(format!("{out:?}{after:?}"), format!("{again:?}{after_again:?}"));
        match out {
            Ok(h) => {
                prop_assert!(h.header_size_bits <= payload.len() as u64 * 8);
                let end = h.header_size_bits.div_ceil(8) as usize;
                let (cut, after_cut) = parse(&payload[..end], &seq, &state, layer);
                prop_assert_eq!(format!("{cut:?}{after_cut:?}"), format!("{:?}{after:?}", Ok::<_, String>(h)));
            }
            Err(_) => prop_assert_eq!(format!("{after:?}"), format!("{state:?}")),
        }
    }

    /// The basic parser on arbitrary bytes: never a panic, never a header longer than its input.
    #[test]
    fn the_basic_parser_on_arbitrary_bytes(payload in proptest::collection::vec(any::<u8>(), 0..32)) {
        if let Ok(h) = parse_frame_header_basic(&payload) {
            prop_assert!(h.header_size_bits <= payload.len() as u64 * 8);
            prop_assert!(h.header_size_bytes <= payload.len());
        }
    }
}

bitvue_test_alloc::install!();
