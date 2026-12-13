//! Edge cases, truth tables and properties for the OBU / container / sequence-header layer
//! (audit U08, #782): `obu`, `leb128`, `ivf`, `sequence`, `dependency`, `packet_headers`.
//!
//! Expected values come from the AV1 spec's syntax tables (5.3, 5.5) written out independently
//! here, not from the parser under test.

use bitvue_av1_codec::ivf::{parse_ivf_packets, IvfTruncation, IVF_MAX_FRAME_SIZE};
use bitvue_av1_codec::leb128::MAX_LEB128_BYTES;
use bitvue_av1_codec::sequence::{
    Av1Profile, ChromaSamplePosition, ColorPrimaries, MatrixCoefficients, SequenceHeader,
    TransferCharacteristics,
};
use bitvue_av1_codec::{
    decode_uleb128, encode_uleb128, extract_obu_data, extract_required_obus, is_av1_ivf, is_ivf,
    leb128_size, parse_all_obus, parse_all_obus_resilient, parse_av1, parse_ivf_frames,
    parse_ivf_header, parse_obu, parse_sequence_header, DependencyGraph, ExtractionRequest,
    ObuIterator, ObuType, PacketHeaders,
};
use bitvue_engine::event::Severity;
use bitvue_engine::{BitvueError, StreamId};
use proptest::prelude::*;

// ---------------------------------------------------------------------------------------------
// Builders
// ---------------------------------------------------------------------------------------------

/// Spec 5.3.1-5.3.3 `obu_header()` + optional `obu_size`, then the payload.
fn obu(obu_type: u8, ext: Option<(u8, u8)>, has_size: bool, payload: &[u8]) -> Vec<u8> {
    let mut out =
        vec![(obu_type << 3) | (u8::from(ext.is_some()) << 2) | (u8::from(has_size) << 1)];
    if let Some((tid, sid)) = ext {
        out.push((tid << 5) | (sid << 3));
    }
    if has_size {
        out.extend(encode_uleb128(payload.len() as u64));
    }
    out.extend_from_slice(payload);
    out
}

/// A 32-byte IVF file header followed by `frames` as `(timestamp, data)`.
fn ivf(header_size: u16, frames: &[(u64, Vec<u8>)]) -> Vec<u8> {
    let mut out = b"DKIF".to_vec();
    out.extend(0u16.to_le_bytes()); // version
    out.extend(header_size.to_le_bytes());
    out.extend(b"AV01");
    out.extend(352u16.to_le_bytes());
    out.extend(288u16.to_le_bytes());
    out.extend(30u32.to_le_bytes()); // rate
    out.extend(1u32.to_le_bytes()); // scale
    out.extend((frames.len() as u32).to_le_bytes());
    out.extend([0u8; 4]);
    for (ts, data) in frames {
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(ts.to_le_bytes());
        out.extend(data);
    }
    out
}

/// `(value, width)` fields packed MSB first, as the spec's `f(n)`.
#[derive(Default, Clone)]
struct Bits(Vec<bool>);

impl Bits {
    fn put(&mut self, value: u64, width: u8) -> &mut Self {
        for i in (0..width).rev() {
            self.0.push((value >> i) & 1 == 1);
        }
        self
    }

    fn bytes(&self) -> Vec<u8> {
        let mut out = vec![0u8; self.0.len().div_ceil(8)];
        for (i, &bit) in self.0.iter().enumerate() {
            out[i / 8] |= u8::from(bit) << (7 - i % 8);
        }
        out
    }
}

/// The part of a `reduced_still_picture_header` sequence header before `color_config()`:
/// a 2x2 still picture with every tool off.
fn reduced_seq_prefix(profile: u8) -> Bits {
    let mut b = Bits::default();
    b.put(u64::from(profile), 3).put(1, 1).put(1, 1); // seq_profile, still, reduced
    b.put(31, 5); // seq_level_idx[0]
    b.put(0, 4).put(0, 4).put(1, 1).put(1, 1); // width/height bits, max size - 1
    b.put(0, 3); // 128x128 sb, filter intra, intra edge filter
    b.put(0, 3); // superres, cdef, restoration
    b
}

fn test_clip(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../test_data")
        .join(name);
    std::fs::read(path).unwrap()
}

const CLIPS: [&str; 4] = [
    "av1_aomenc_testsrc2.ivf",
    "av1_aomenc_33x17_mono.ivf",
    "av1_aomenc_98x50_444.ivf",
    "av1_aomenc_decoder_model.ivf",
];

// ---------------------------------------------------------------------------------------------
// LEB128
// ---------------------------------------------------------------------------------------------

#[test]
fn leb128_eight_bytes_is_the_cap_and_a_ninth_is_never_read() {
    // The largest value: 56 one-bits in 8 groups.
    let max = [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F];
    assert_eq!(decode_uleb128(&max).unwrap(), ((1 << 56) - 1, 8));
    // A continuation bit on the 8th byte is refused even if a valid 9th byte follows.
    let mut nine = [0x80u8; 9];
    nine[8] = 0x00;
    assert!(decode_uleb128(&nine).is_err());
    // Padding (non-minimal) encodings up to the cap decode to the same value and length.
    for len in 1..=MAX_LEB128_BYTES {
        let mut padded = vec![0x85u8; len];
        padded[1..].fill(0x80);
        *padded.last_mut().unwrap() &= 0x7F;
        if len == 1 {
            padded[0] = 0x05;
        }
        assert_eq!(decode_uleb128(&padded).unwrap(), (5, len), "{padded:02x?}");
    }
}

#[test]
fn leb128_cut_short_inside_a_value_is_an_error_at_every_length() {
    for len in 1..MAX_LEB128_BYTES {
        assert!(decode_uleb128(&vec![0x80; len]).is_err(), "{len} bytes");
    }
    assert!(decode_uleb128(&[]).is_err());
}

/// The encoder writes any `u64`; the decoder only takes what AV1 allows (56 bits). Values at and
/// past 2^56 need 9 or 10 bytes and are refused, never wrapped into a smaller value.
#[test]
fn leb128_values_past_56_bits_encode_but_do_not_decode() {
    for value in [1u64 << 56, (1 << 63) | 1, u64::MAX] {
        let encoded = encode_uleb128(value);
        assert_eq!(encoded.len(), leb128_size(value));
        assert!(encoded.len() > MAX_LEB128_BYTES);
        assert!(decode_uleb128(&encoded).is_err(), "{value:#x}");
    }
    assert_eq!(leb128_size(u64::MAX), 10);
}

// ---------------------------------------------------------------------------------------------
// OBU
// ---------------------------------------------------------------------------------------------

#[test]
fn every_obu_type_code_and_extension_id_combination_parses_back() {
    for obu_type in 0..16u8 {
        for tid in 0..8u8 {
            for sid in 0..4u8 {
                let data = obu(obu_type, Some((tid, sid)), true, &[0xAB]);
                let (parsed, len) = parse_obu(&data, 0).unwrap();
                assert_eq!(parsed.header.obu_type as u8, obu_type);
                assert_eq!(
                    (parsed.header.temporal_id, parsed.header.spatial_id),
                    (tid, sid)
                );
                assert_eq!((len, parsed.payload_size), (4, 1));
            }
        }
    }
}

#[test]
fn obu_size_over_the_100_mb_cap_is_refused_before_looking_for_the_data() {
    const CAP: u64 = 100 * 1024 * 1024;
    let mut over = vec![0x12];
    over.extend(encode_uleb128(CAP + 1));
    assert!(matches!(
        parse_obu(&over, 0),
        Err(BitvueError::InvalidData(_))
    ));
    // At the cap the size is fine and only the data is missing.
    let mut at = vec![0x12];
    at.extend(encode_uleb128(CAP));
    assert!(matches!(
        parse_obu(&at, 0),
        Err(BitvueError::UnexpectedEof(_))
    ));
}

#[test]
fn obu_whose_size_field_is_cut_off_is_an_error() {
    // has_size set and nothing after the header, or a LEB128 still continuing at the end
    for data in [vec![0x12], vec![0x12, 0x80], vec![0x36, 0x00, 0x80, 0x80]] {
        assert!(parse_obu(&data, 0).is_err(), "{data:02x?}");
        assert!(parse_all_obus(&data).is_err());
    }
}

/// Where each OBU-layer error points: the forbidden bit at bit 0 of the OBU, a payload that runs
/// past the data at the stream byte where the OBU would end.
#[test]
fn obu_errors_carry_the_position_of_the_fault() {
    match parse_obu(&[0x92, 0x00], 0) {
        Err(BitvueError::Parse { offset, message }) => {
            assert_eq!(offset, 0);
            assert!(message.contains("forbidden"), "{message}");
        }
        other => panic!("{other:?}"),
    }
    // A 5-byte payload with 1 byte present, after a 2-byte temporal delimiter: the OBU would
    // end at 2 + 1 (header) + 1 (size) + 5.
    let data = [obu(2, None, true, &[]), vec![0x12, 0x05, 0xAA]].concat();
    match parse_obu(&data, 2) {
        Err(BitvueError::UnexpectedEof(end)) => assert_eq!(end, 9),
        other => panic!("{other:?}"),
    }
}

/// The resilient parser grades a format error (`Parse`) at 85 with its own message, a cut at
/// 100 as fatal.
#[test]
fn resilient_diagnostics_grade_format_errors_and_cuts_differently() {
    let (_, diags) = parse_all_obus_resilient(&[0x92, 0x00], StreamId::A);
    assert_eq!(diags[0].message, "obu_forbidden_bit is not 0");
    assert_eq!(
        (diags[0].impact_score, diags[0].severity),
        (85, Severity::Error)
    );
    let (_, diags) = parse_all_obus_resilient(&[0x12, 0x05, 0xAA], StreamId::A);
    assert_eq!(diags[0].message, "Unexpected end of file");
    assert_eq!(
        (diags[0].impact_score, diags[0].severity),
        (100, Severity::Fatal)
    );
}

#[test]
fn obu_without_a_size_field_takes_the_rest_of_the_data() {
    let data = obu(15, Some((1, 2)), false, &[1, 2, 3]);
    let (parsed, len) = parse_obu(&data, 0).unwrap();
    assert_eq!(
        (len, parsed.payload_size, &*parsed.payload),
        (5, 3, &[1u8, 2, 3][..])
    );
    // ... including nothing at all.
    let (empty, len) = parse_obu(&[0x78], 0).unwrap();
    assert_eq!((len, empty.payload_size), (1, 0));
}

#[test]
fn resilient_parse_gives_up_after_ten_errors_with_a_fatal_diagnostic() {
    // Every byte has the forbidden bit set.
    let (obus, diags) = parse_all_obus_resilient(&[0xFF; 64], StreamId::A);
    assert!(obus.is_empty());
    assert_eq!(diags.len(), 11);
    let last = diags.last().unwrap();
    assert_eq!((last.count, last.offset_bytes), (10, 10));
    assert!(last.message.contains("Too many"));
    // Empty input: nothing, no diagnostics.
    let (obus, diags) = parse_all_obus_resilient(&[], StreamId::A);
    assert!(obus.is_empty() && diags.is_empty());
}

// ---------------------------------------------------------------------------------------------
// IVF
// ---------------------------------------------------------------------------------------------

#[test]
fn ivf_header_short_of_32_bytes_is_insufficient_data() {
    let full = ivf(32, &[]);
    for len in [0, 4, 31] {
        assert!(matches!(
            parse_ivf_header(&full[..len]),
            Err(BitvueError::InsufficientData { needed: 32, available }) if available == len
        ));
    }
    assert!(parse_ivf_header(&full).is_ok());
    // The signature checks need 4 / 12 bytes.
    assert!(!is_ivf(&full[..3]) && is_ivf(&full[..4]));
    assert!(!is_av1_ivf(&full[..11]) && is_av1_ivf(&full[..12]));
}

#[test]
fn ivf_header_size_past_the_data_gives_no_frames() {
    let data = ivf(u16::MAX, &[(0, vec![0x12, 0x00])]);
    let (header, frames) = parse_ivf_frames(&data).unwrap();
    assert_eq!(header.header_size, u16::MAX);
    assert!(frames.is_empty());
}

#[test]
fn ivf_frame_size_limits() {
    let frame_header = |size: u32| {
        let mut d = ivf(32, &[]);
        d.extend(size.to_le_bytes());
        d.extend(7u64.to_le_bytes());
        d
    };
    // Over the cap (and the u32 maximum) ends the list, reported, not an allocation (#928).
    for size in [IVF_MAX_FRAME_SIZE as u32 + 1, u32::MAX] {
        let p = parse_ivf_packets(&frame_header(size)).unwrap();
        assert!(p.frames.is_empty());
        assert_eq!(
            p.truncation,
            Some(IvfTruncation::OversizedFrame {
                index: 0,
                offset: 32,
                declared: size
            })
        );
    }
    // At the cap the frame is only cut short: the list ends there.
    let (_, frames) = parse_ivf_frames(&frame_header(IVF_MAX_FRAME_SIZE as u32)).unwrap();
    assert!(frames.is_empty());
    // A zero-size frame is a frame.
    let (_, frames) = parse_ivf_frames(&frame_header(0)).unwrap();
    assert_eq!(
        (frames.len(), frames[0].timestamp, frames[0].data.len()),
        (1, 7, 0)
    );
    // A frame header cut short ends the list.
    let mut d = ivf(32, &[(1, vec![0x12, 0x00])]);
    d.extend([0u8; 11]);
    assert_eq!(parse_ivf_frames(&d).unwrap().1.len(), 1);
}

#[test]
fn ivf_temporal_id_is_the_first_frame_obus_after_any_others() {
    let td = obu(2, None, true, &[]);
    let seq = obu(1, Some((0, 0)), true, &[0; 3]);
    let frame = obu(6, Some((5, 1)), true, &[0; 2]);
    let unit = [td.clone(), seq, frame.clone()].concat();
    let cases: [(Vec<u8>, u8); 5] = [
        (unit, 5),
        // frame header OBU
        (obu(3, Some((3, 0)), true, &[]), 3),
        // no frame OBU, or the walk stops at an OBU without a size field
        (td.clone(), 0),
        ([obu(15, None, false, &[0; 4]), frame.clone()].concat(), 0),
        // a size field that runs past the data
        ([td, vec![0x12, 0x80]].concat(), 0),
    ];
    for (i, (data, tid)) in cases.into_iter().enumerate() {
        let (_, frames) = parse_ivf_frames(&ivf(32, &[(0, data)])).unwrap();
        assert_eq!(frames[0].temporal_id, tid, "case {i}");
    }
}

// ---------------------------------------------------------------------------------------------
// Sequence header: operating points, timing, color config
// ---------------------------------------------------------------------------------------------

/// One operating point as coded: `(idc, seq_level_idx, tier, decoder_model, delay)`.
type Op = (u16, u8, bool, Option<(u32, u32, bool)>, Option<u8>);

/// A full (not reduced) sequence header with timing info (`num_ticks_per_picture_minus_1` as
/// given), a decoder model with 32-bit buffer delays, and `ops`. `film_grain_params_present`
/// is 1: it is the last bit, so a misread anywhere shifts it.
fn seq_with_ops(num_ticks_minus_1: Option<u32>, ops: &[Op]) -> Bits {
    let mut b = Bits::default();
    b.put(0, 3).put(0, 1).put(0, 1); // profile 0, not still
    b.put(1, 1); // timing_info_present_flag
    b.put(1001, 32).put(60000, 32); // num_units_in_display_tick, time_scale
    match num_ticks_minus_1 {
        Some(v) => {
            b.put(1, 1);
            // uvlc(): leadingZeros zeros, a one, then leadingZeros bits of value - (2^lz - 1)
            let x = u64::from(v) + 1;
            let lz = 63 - x.leading_zeros() as u8;
            b.put(0, lz).put(1, 1).put(x - (1 << lz), lz);
        }
        None => {
            b.put(0, 1);
        }
    }
    b.put(1, 1); // decoder_model_info_present_flag
    b.put(31, 5).put(90, 32).put(4, 5).put(7, 5); // 32-bit buffer delays
    b.put(1, 1); // initial_display_delay_present_flag
    b.put(ops.len() as u64 - 1, 5);
    for &(idc, level, tier, model, delay) in ops {
        b.put(u64::from(idc), 12).put(u64::from(level), 5);
        if level > 7 {
            b.put(u64::from(tier), 1);
        }
        b.put(u64::from(model.is_some()), 1);
        if let Some((dec, enc, low)) = model {
            b.put(u64::from(dec), 32)
                .put(u64::from(enc), 32)
                .put(u64::from(low), 1);
        }
        b.put(u64::from(delay.is_some()), 1);
        if let Some(d) = delay {
            b.put(u64::from(d - 1), 4);
        }
    }
    b.put(15, 4).put(15, 4).put(65535, 16).put(65535, 16); // 65536 x 65536
    b.put(0, 1); // frame_id_numbers_present_flag
    b.put(0, 3).put(0, 4).put(0, 1); // sb/intra tools, inter tools, enable_order_hint
    b.put(1, 1); // seq_choose_screen_content_tools
    b.put(1, 1); // seq_choose_integer_mv
    b.put(0, 3); // superres, cdef, restoration
    b.put(0, 1)
        .put(0, 1)
        .put(0, 1)
        .put(0, 1)
        .put(0, 2)
        .put(0, 1); // 8-bit 4:2:0, no description
    b.put(1, 1); // film_grain_params_present
    b
}

#[test]
fn thirty_two_operating_points_at_their_field_limits() {
    let ops: Vec<Op> = (0..32u16)
        .map(|i| {
            let level = [0, 7, 8, 31][usize::from(i % 4)];
            let tier = level > 7 && i % 3 == 0;
            let model = (i % 2 == 0).then_some((u32::MAX - u32::from(i), u32::from(i), i % 4 == 0));
            let delay = (i % 5 != 0).then_some([1, 16][usize::from(i % 2)]);
            let idc = if i == 31 { 0xFFF } else { i * 101 };
            (idc, level, tier, model, delay)
        })
        .collect();
    let seq = parse_sequence_header(&seq_with_ops(Some(u32::MAX - 1), &ops).bytes()).unwrap();
    assert_eq!(seq.operating_points.len(), 32);
    for (i, (op, &(idc, level, tier, model, delay))) in
        seq.operating_points.iter().zip(&ops).enumerate()
    {
        assert_eq!(
            (op.idc, op.seq_level_idx, op.seq_tier),
            (idc, level, tier),
            "op {i}"
        );
        assert_eq!(op.decoder_model_present, model.is_some(), "op {i}");
        let params = op.operating_parameters.as_ref().map(|p| {
            (
                p.decoder_buffer_delay,
                p.encoder_buffer_delay,
                p.low_delay_mode,
            )
        });
        assert_eq!(params, model, "op {i}");
        assert_eq!(op.initial_display_delay, delay, "op {i}");
    }
    let timing = seq.timing_info.unwrap();
    // num_ticks_per_picture_minus_1 at its largest (2^32 - 2): the +1 does not overflow.
    assert_eq!(timing.num_ticks_per_picture, Some(u32::MAX));
    assert_eq!(
        seq.decoder_model_info.unwrap().buffer_delay_length_minus_1,
        31
    );
    assert_eq!((seq.max_frame_width, seq.max_frame_height), (65536, 65536));
    assert!(seq.film_grain_params_present, "every bit lined up");
}

#[test]
fn every_truncation_of_a_sequence_header_is_an_error() {
    let ops: [Op; 2] = [
        (0x101, 8, true, Some((5, 6, true)), Some(3)),
        (0, 0, false, None, None),
    ];
    for bits in [seq_with_ops(None, &ops), seq_with_ops(Some(0), &ops)] {
        let bytes = bits.bytes();
        assert!(
            parse_sequence_header(&bytes)
                .unwrap()
                .film_grain_params_present
        );
        for len in 0..bytes.len() {
            assert!(
                parse_sequence_header(&bytes[..len]).is_err(),
                "{len}/{}",
                bytes.len()
            );
        }
    }
}

/// `(bit_depth, mono, planes, color_range, ssx, ssy, csp, separate_uv_delta_q)`.
type Derived = (u8, bool, u8, bool, bool, bool, u8, bool);

/// One `color_config()` input: the coded fields, `None` where the syntax does not read one.
#[derive(Debug, Clone, Copy)]
struct ColorCase {
    profile: u8,
    high_bitdepth: bool,
    twelve_bit: bool,
    mono: bool,
    /// `(cp, tc, mc)` when `color_description_present_flag`
    description: Option<(u8, u8, u8)>,
    color_range: bool,
    subsampling: (bool, bool),
    csp: u8,
    separate_uv_delta_q: bool,
}

/// What spec 5.5.2 reads for `c` (encoder side) and what it derives (decoder side): written
/// straight from the syntax table, independent of `sequence/color.rs`.
/// Returns the coded bits and the [`Derived`] values.
fn spec_color_config(c: &ColorCase) -> (Bits, Derived) {
    let mut b = reduced_seq_prefix(c.profile);
    b.put(u64::from(c.high_bitdepth), 1);
    let bit_depth = if c.profile == 2 && c.high_bitdepth {
        b.put(u64::from(c.twelve_bit), 1);
        if c.twelve_bit {
            12
        } else {
            10
        }
    } else if c.high_bitdepth {
        10
    } else {
        8
    };
    let mono = if c.profile == 1 {
        false
    } else {
        b.put(u64::from(c.mono), 1);
        c.mono
    };
    b.put(u64::from(c.description.is_some()), 1);
    let (cp, tc, mc) = c.description.unwrap_or((2, 2, 2));
    if c.description.is_some() {
        b.put(u64::from(cp), 8)
            .put(u64::from(tc), 8)
            .put(u64::from(mc), 8);
    }
    let derived = if mono {
        b.put(u64::from(c.color_range), 1);
        (bit_depth, true, 1, c.color_range, true, true, 0, false)
    } else {
        let (range, ssx, ssy, csp) = if (cp, tc, mc) == (1, 13, 0) {
            (true, false, false, 0)
        } else {
            b.put(u64::from(c.color_range), 1);
            let (ssx, ssy) = match c.profile {
                0 => (true, true),
                1 => (false, false),
                _ if bit_depth == 12 => {
                    b.put(u64::from(c.subsampling.0), 1);
                    if c.subsampling.0 {
                        b.put(u64::from(c.subsampling.1), 1);
                    }
                    (c.subsampling.0, c.subsampling.0 && c.subsampling.1)
                }
                _ => (true, false),
            };
            let csp = if ssx && ssy {
                b.put(u64::from(c.csp), 2);
                c.csp
            } else {
                0
            };
            (c.color_range, ssx, ssy, csp)
        };
        b.put(u64::from(c.separate_uv_delta_q), 1);
        (
            bit_depth,
            false,
            3,
            range,
            ssx,
            ssy,
            csp,
            c.separate_uv_delta_q,
        )
    };
    b.put(1, 1); // film_grain_params_present: the sentinel after color_config
    (b, derived)
}

/// Every combination of the inputs `color_config()` branches on, for the three defined
/// profiles, against the spec's table: each must parse to the derived values and leave the
/// reader exactly at `film_grain_params_present`.
#[test]
fn color_config_truth_table_matches_the_spec() {
    let mut seen = std::collections::HashSet::new();
    let flags = [false, true];
    for profile in 0..=2u8 {
        for high_bitdepth in flags {
            for twelve_bit in flags {
                for mono in flags {
                    for description in [None, Some((1, 13, 0)), Some((9, 16, 9)), Some((1, 13, 1))]
                    {
                        for color_range in flags {
                            for ssx in flags {
                                for ssy in flags {
                                    for csp in 0..4u8 {
                                        for separate_uv_delta_q in flags {
                                            let case = ColorCase {
                                                profile,
                                                high_bitdepth,
                                                twelve_bit,
                                                mono,
                                                description,
                                                color_range,
                                                subsampling: (ssx, ssy),
                                                csp,
                                                separate_uv_delta_q,
                                            };
                                            let (bits, want) = spec_color_config(&case);
                                            if !seen.insert(bits.0.clone()) {
                                                continue;
                                            }
                                            check_color_case(&case, &bits, want);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    // Every distinct coded form was checked; the count pins the enumeration itself.
    // Per profile (hand count): 0 -> 2 x (8 mono + 2 sRGB + 3 x 2 x 4 x 2) = 116,
    // 1 -> 2 x (2 + 3 x 2 x 2) = 28, 2 -> 3 depths x (8 + 2) + 2 x 12 + 3 x 2 x 6 x 2 = 126.
    assert_eq!(seen.len(), 270);
}

fn check_color_case(case: &ColorCase, bits: &Bits, want: Derived) {
    let seq = parse_sequence_header(&bits.bytes()).unwrap_or_else(|e| panic!("{case:?}: {e:?}"));
    let c = &seq.color_config;
    let csp = match c.chroma_sample_position {
        ChromaSamplePosition::Unknown => 0,
        ChromaSamplePosition::Vertical => 1,
        ChromaSamplePosition::Colocated => 2,
        ChromaSamplePosition::Reserved => 3,
    };
    let got = (
        c.bit_depth,
        c.mono_chrome,
        c.num_planes,
        c.color_range,
        c.subsampling_x,
        c.subsampling_y,
        csp,
        c.separate_uv_delta_q,
    );
    assert_eq!(got, want, "{case:?}");
    assert!(seq.film_grain_params_present, "{case:?}: misaligned");
    if case.description.is_none() {
        assert_eq!(c.color_primaries, ColorPrimaries::Unspecified);
    }
    // Without the sentinel: one byte fewer is an error, otherwise the padding reads as 0.
    let mut short = bits.clone();
    short.0.pop();
    match parse_sequence_header(&short.bytes()) {
        Err(_) => assert!(short.0.len().is_multiple_of(8), "{case:?}"),
        Ok(seq) => assert!(!seq.film_grain_params_present && !short.0.len().is_multiple_of(8)),
    }
}

// ---------------------------------------------------------------------------------------------
// Real clips
// ---------------------------------------------------------------------------------------------

/// The IVF and OBU layers agree on every real clip: the IVF frames concatenate to the raw
/// stream, the OBU walk covers every byte, and the dependency extraction of each frame is a
/// sorted set of real OBUs that contains the frame itself.
#[test]
fn real_clips_walk_end_to_end() {
    for name in CLIPS {
        let data = test_clip(name);
        let (header, frames) = parse_ivf_frames(&data).unwrap();
        assert_eq!(header.frame_count as usize, frames.len(), "{name}");
        let raw = extract_obu_data(&data).unwrap();
        assert_eq!(
            raw.len(),
            frames.iter().map(|f| f.data.len()).sum::<usize>()
        );
        let obus = parse_all_obus(&raw).unwrap();
        assert_eq!(
            obus.iter().map(|o| o.total_size as usize).sum::<usize>(),
            raw.len()
        );
        let (resilient, diags) = parse_all_obus_resilient(&raw, StreamId::A);
        assert!(diags.is_empty() && resilient.len() == obus.len(), "{name}");
        assert!(
            parse_av1(&data).unwrap().sequence_header.is_some(),
            "{name}"
        );

        let graph = DependencyGraph::build(&obus);
        for target in 0..graph.frame_count() {
            let request = ExtractionRequest {
                target_frame: target,
                context_before: 1,
                context_after: 1,
                include_sequence_header: true,
            };
            let result = extract_required_obus(&request, &graph, &obus);
            assert!(result.obu_indices.windows(2).all(|w| w[0] < w[1]));
            assert!(result.obu_indices.contains(&graph.frames[target].obu_index));
            assert!(result.obu_indices.iter().all(|&i| i < obus.len()));
            assert!(result
                .obu_indices
                .iter()
                .any(|&i| obus[i].header.obu_type == ObuType::SequenceHeader));
        }

        let mut headers = PacketHeaders::default(); // the same as `new()`
        for (i, frame) in frames.iter().enumerate() {
            assert!(headers.read(&frame.data).is_some(), "{name} packet {i}");
        }
    }
}

/// `Av1Info`'s accessors read the stream's sequence header, and are all `None` without one.
#[test]
fn av1_info_accessors_report_the_sequence_header() {
    for (name, (w, h, depth, profile)) in [
        (
            "av1_aomenc_33x17_420_10bit.ivf",
            (33, 17, 10, Av1Profile::Main),
        ),
        ("av1_aomenc_98x50_444.ivf", (98, 50, 8, Av1Profile::High)),
        (
            "av1_aomenc_98x50_422.ivf",
            (98, 50, 8, Av1Profile::Professional),
        ),
    ] {
        let info = parse_av1(&test_clip(name)).unwrap();
        assert_eq!(
            (
                info.width(),
                info.height(),
                info.bit_depth(),
                info.profile()
            ),
            (Some(w), Some(h), Some(depth), Some(&profile)),
            "{name}"
        );
    }
    let info = parse_av1(&obu(2, None, true, &[])).unwrap();
    assert_eq!(
        (
            info.width(),
            info.height(),
            info.bit_depth(),
            info.profile()
        ),
        (None, None, None, None)
    );
}

// ---------------------------------------------------------------------------------------------
// Properties
// ---------------------------------------------------------------------------------------------

fn config(cases: u32) -> ProptestConfig {
    ProptestConfig {
        cases,
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

/// Every parser of this layer on one input; none may panic.
fn parse_everything(data: &[u8]) {
    let _ = parse_all_obus(data);
    let (obus, _) = parse_all_obus_resilient(data, StreamId::A);
    for o in &obus {
        assert!(o.offset + o.total_size <= data.len() as u64);
    }
    let _ = parse_sequence_header(data);
    let _ = parse_ivf_frames(data);
    let _ = parse_av1(data);
    let _ = decode_uleb128(data);
    let _ = ObuIterator::new(data).count();
    let _ = PacketHeaders::new().read(data);
    let graph = DependencyGraph::build(&obus);
    let request = ExtractionRequest {
        target_frame: graph.frame_count().saturating_sub(1),
        context_before: usize::MAX,
        context_after: usize::MAX,
        include_sequence_header: true,
    };
    let _ = extract_required_obus(&request, &graph, &obus);
}

proptest! {
    #![proptest_config(config(256))]

    #[test]
    fn obu_header_and_payload_round_trip(
        obu_type in 0..16u8,
        ext in proptest::option::of((0..8u8, 0..4u8)),
        has_size in any::<bool>(),
        payload in proptest::collection::vec(any::<u8>(), 0..300),
        trailing in proptest::collection::vec(any::<u8>(), 0..4),
    ) {
        let mut data = obu(obu_type, ext, has_size, &payload);
        let coded = data.len();
        if has_size {
            data.extend(&trailing);
        }
        let (parsed, len) = parse_obu(&data, 0).unwrap();
        prop_assert_eq!(parsed.header.obu_type as u8, obu_type);
        prop_assert_eq!(parsed.header.has_extension, ext.is_some());
        prop_assert_eq!(parsed.header.has_size, has_size);
        let (tid, sid) = ext.unwrap_or((0, 0));
        prop_assert_eq!((parsed.header.temporal_id, parsed.header.spatial_id), (tid, sid));
        prop_assert_eq!(parsed.header.header_size, 1 + usize::from(ext.is_some()));
        prop_assert_eq!(len, coded);
        prop_assert_eq!(&*parsed.payload, &payload[..]);
        // The same OBU later in a buffer parses the same, at its offset.
        let mut shifted = obu(2, None, true, &[]);
        shifted.extend(&data);
        let (moved, moved_len) = parse_obu(&shifted, 2).unwrap();
        prop_assert_eq!((moved.offset, moved_len), (2, len));
    }

    #[test]
    fn ivf_frames_round_trip_and_truncation_keeps_a_prefix(
        frames in proptest::collection::vec(
            (any::<u64>(), proptest::collection::vec(any::<u8>(), 0..64)), 0..8),
        cut in any::<prop::sample::Index>(),
    ) {
        let data = ivf(32, &frames);
        let (header, parsed) = parse_ivf_frames(&data).unwrap();
        prop_assert_eq!(header.frame_count as usize, frames.len());
        prop_assert_eq!(parsed.len(), frames.len());
        for (p, (ts, d)) in parsed.iter().zip(&frames) {
            prop_assert_eq!((p.timestamp, &p.data, p.size as usize), (*ts, d, d.len()));
        }
        let raw: Vec<u8> = frames.iter().flat_map(|(_, d)| d.clone()).collect();
        prop_assert_eq!(extract_obu_data(&data).unwrap(), raw);

        // Cutting the file anywhere past the header keeps exactly the frames wholly before the cut.
        let at = 32 + cut.index(data.len() - 31);
        let (_, kept) = parse_ivf_frames(&data[..at]).unwrap();
        let mut end = 32;
        let whole = frames.iter().take_while(|(_, d)| { end += 12 + d.len(); end <= at }).count();
        prop_assert_eq!(kept.len(), whole);
    }

    #[test]
    fn leb128_round_trips_every_56_bit_value(value in 0u64..(1 << 56)) {
        let encoded = encode_uleb128(value);
        prop_assert_eq!(encoded.len(), leb128_size(value));
        prop_assert_eq!(decode_uleb128(&encoded).unwrap(), (value, encoded.len()));
    }

    #[test]
    fn random_bytes_never_panic(data in proptest::collection::vec(any::<u8>(), 0..256)) {
        parse_everything(&data);
        // The same bytes behind an IVF header and as one IVF frame.
        let mut wrapped = ivf(32, &[(0, data.clone())]);
        parse_everything(&wrapped);
        wrapped.truncate(40);
        parse_everything(&wrapped);
    }
}

proptest! {
    #![proptest_config(config(128))]

    /// Real clips with a few bytes changed, then cut anywhere: every parser of this layer
    /// returns (ok or an error) on every packet, the whole file, and its raw OBU stream.
    #[test]
    fn mutated_real_clips_never_panic(
        clip in 0..CLIPS.len(),
        edits in proptest::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..8),
        cut in any::<prop::sample::Index>(),
    ) {
        let mut data = test_clip(CLIPS[clip]);
        for (at, byte) in &edits {
            let i = at.index(data.len());
            data[i] = *byte;
        }
        data.truncate(cut.index(data.len() + 1));
        parse_everything(&data);
        if let Ok((_, frames)) = parse_ivf_frames(&data) {
            let mut headers = PacketHeaders::new();
            for frame in &frames {
                parse_everything(&frame.data);
                let _ = headers.read(&frame.data);
            }
            if let Ok(raw) = extract_obu_data(&data) {
                parse_everything(&raw);
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Known bugs, reproduced on main (audit U08). Each `#[ignore]` test states the spec / dav1d
// behaviour and fails today; the linked issue fixes it and removes the `ignore`.
// ---------------------------------------------------------------------------------------------

/// Spec 6.2.3: `extension_header_reserved_3bits` "must be set to 0. The value is ignored by a
/// decoder." dav1d reads the three bits and drops them (`obu.c`, `dav1d_parse_obus`). The parser
/// refuses the OBU instead, so a stream from a later spec revision that uses these bits stops
/// at its first layered OBU.
#[test]
#[ignore = "#1068"]
fn extension_reserved_bits_are_ignored_not_refused() {
    for reserved in 0..8u8 {
        // OBU_PADDING with extension (tid 7, sid 3) and a 0-byte size field
        let data = [0x7E, 0xF8 | reserved, 0x00];
        let (parsed, len) = parse_obu(&data, 0).unwrap_or_else(|e| panic!("{reserved}: {e}"));
        assert_eq!(len, 3);
        assert_eq!(
            (parsed.header.temporal_id, parsed.header.spatial_id),
            (7, 3)
        );
    }
}

/// A LEB128 `obu_size` that the data ends inside is a truncation (end of data), like every other
/// cut in this layer, not a "longer than 8 bytes" format error; `parse_all_obus_resilient` grades
/// the two differently (Fatal/100 vs Error/85).
#[test]
#[ignore = "#1069"]
fn leb128_cut_short_is_reported_as_end_of_data() {
    for len in 1..MAX_LEB128_BYTES {
        let err = decode_uleb128(&vec![0x80; len]).unwrap_err();
        assert!(
            matches!(err, BitvueError::UnexpectedEof(_)),
            "{len} bytes: {err:?}"
        );
    }
    // The same cut inside an OBU's size field, seen by the resilient parser.
    let (_, diags) = parse_all_obus_resilient(&[0x12, 0x80], StreamId::A);
    assert_eq!(diags[0].message, "Unexpected end of file", "{:?}", diags[0]);
}

/// A packet (IVF frame, MP4/MKV sample) bounds its last OBU when that OBU has no `obu_size`
/// (`obu_has_size_field = 0`: "the OBU extends to the end of the packet"); dav1d parses every
/// packet on its own. `extract_obu_data` (and `parse_av1` through it) concatenates the packets
/// first, so such an OBU swallows every packet after it.
#[test]
#[ignore = "#1070"]
fn a_sizeless_last_obu_ends_at_its_packet_not_at_the_end_of_the_file() {
    // Each packet: a temporal delimiter, then a padding OBU without a size field.
    let packet = [obu(2, None, true, &[]), obu(15, None, false, &[0xAA, 0xBB])].concat();
    let file = ivf(32, &[(0, packet.clone()), (1, packet.clone()), (2, packet)]);
    let info = parse_av1(&file).unwrap();
    assert_eq!(info.obu_count, 6, "two OBUs in each of the three packets");
}

// ---------------------------------------------------------------------------------------------
// Sequence header writer: round trip, bit flips and truncation of real headers
// ---------------------------------------------------------------------------------------------

/// `uvlc()` (spec 4.10.3) for `value`: `leadingZeros` zeros, a one, then the low bits.
fn put_uvlc(b: &mut Bits, value: u32) {
    let x = u64::from(value) + 1;
    let lz = 63 - x.leading_zeros() as u8;
    b.put(0, lz).put(1, 1).put(x - (1 << lz), lz);
}

/// The code a descriptor enum was read from (the inverse of its `from_u8`).
fn code_of<T: PartialEq>(from_u8: fn(u8) -> T, value: &T) -> u64 {
    u64::from((0..=255u8).find(|&v| from_u8(v) == *value).unwrap())
}

/// Spec 5.5 `sequence_header_obu()` written from a parsed header, written out from the syntax
/// table independently of `sequence/parse.rs`. Two codings parse to the same header and are
/// written as the first: `initial_display_delay_present_flag` = 1 with no operating point using
/// it, and a colour description that codes (2, 2, 2).
fn write_seq(h: &SequenceHeader) -> Bits {
    let mut b = Bits::default();
    let profile = match h.profile {
        Av1Profile::Main => 0,
        Av1Profile::High => 1,
        Av1Profile::Professional => 2,
        Av1Profile::Reserved(v) => v,
    };
    let reduced = h.reduced_still_picture_header;
    b.put(u64::from(profile), 3)
        .put(u64::from(h.still_picture), 1)
        .put(u64::from(reduced), 1);
    if reduced {
        b.put(u64::from(h.operating_points[0].seq_level_idx), 5);
    } else {
        b.put(u64::from(h.timing_info.is_some()), 1);
        if let Some(t) = &h.timing_info {
            b.put(u64::from(t.num_units_in_display_tick), 32)
                .put(u64::from(t.time_scale), 32)
                .put(u64::from(t.equal_picture_interval), 1);
            if t.equal_picture_interval {
                put_uvlc(&mut b, t.num_ticks_per_picture.unwrap() - 1);
            }
            b.put(u64::from(h.decoder_model_info.is_some()), 1);
            if let Some(d) = &h.decoder_model_info {
                b.put(u64::from(d.buffer_delay_length_minus_1), 5)
                    .put(u64::from(d.num_units_in_decoding_tick), 32)
                    .put(u64::from(d.buffer_removal_time_length_minus_1), 5)
                    .put(u64::from(d.frame_presentation_time_length_minus_1), 5);
            }
        }
        let delay_present = h
            .operating_points
            .iter()
            .any(|op| op.initial_display_delay.is_some());
        b.put(u64::from(delay_present), 1);
        b.put(h.operating_points.len() as u64 - 1, 5);
        for op in &h.operating_points {
            b.put(u64::from(op.idc), 12)
                .put(u64::from(op.seq_level_idx), 5);
            if op.seq_level_idx > 7 {
                b.put(u64::from(op.seq_tier), 1);
            }
            if let Some(d) = &h.decoder_model_info {
                b.put(u64::from(op.decoder_model_present), 1);
                if op.decoder_model_present {
                    let n = d.buffer_delay_length_minus_1 + 1;
                    let p = op.operating_parameters.unwrap();
                    b.put(u64::from(p.decoder_buffer_delay), n)
                        .put(u64::from(p.encoder_buffer_delay), n)
                        .put(u64::from(p.low_delay_mode), 1);
                }
            }
            if delay_present {
                b.put(u64::from(op.initial_display_delay.is_some()), 1);
                if let Some(d) = op.initial_display_delay {
                    b.put(u64::from(d - 1), 4);
                }
            }
        }
    }
    b.put(u64::from(h.frame_width_bits_minus_1), 4)
        .put(u64::from(h.frame_height_bits_minus_1), 4)
        .put(
            u64::from(h.max_frame_width - 1),
            h.frame_width_bits_minus_1 + 1,
        )
        .put(
            u64::from(h.max_frame_height - 1),
            h.frame_height_bits_minus_1 + 1,
        );
    if !reduced {
        b.put(u64::from(h.frame_id_numbers_present), 1);
        if h.frame_id_numbers_present {
            b.put(u64::from(h.delta_frame_id_length_minus_2.unwrap()), 4)
                .put(u64::from(h.additional_frame_id_length_minus_1.unwrap()), 3);
        }
    }
    for flag in [
        h.use_128x128_superblock,
        h.enable_filter_intra,
        h.enable_intra_edge_filter,
    ] {
        b.put(u64::from(flag), 1);
    }
    if !reduced {
        for flag in [
            h.enable_interintra_compound,
            h.enable_masked_compound,
            h.enable_warped_motion,
            h.enable_dual_filter,
            h.enable_order_hint,
        ] {
            b.put(u64::from(flag), 1);
        }
        if h.enable_order_hint {
            b.put(u64::from(h.enable_jnt_comp), 1)
                .put(u64::from(h.enable_ref_frame_mvs), 1);
        }
        b.put(u64::from(h.seq_choose_screen_content_tools), 1);
        if !h.seq_choose_screen_content_tools {
            b.put(u64::from(h.seq_force_screen_content_tools), 1);
        }
        if h.seq_force_screen_content_tools > 0 {
            b.put(u64::from(h.seq_choose_integer_mv), 1);
            if !h.seq_choose_integer_mv {
                b.put(u64::from(h.seq_force_integer_mv), 1);
            }
        }
        if h.enable_order_hint {
            b.put(u64::from(h.order_hint_bits_minus_1.unwrap()), 3);
        }
    }
    for flag in [h.enable_superres, h.enable_cdef, h.enable_restoration] {
        b.put(u64::from(flag), 1);
    }
    // color_config() (spec 5.5.2)
    let c = &h.color_config;
    b.put(u64::from(c.bit_depth > 8), 1);
    if profile == 2 && c.bit_depth > 8 {
        b.put(u64::from(c.bit_depth == 12), 1);
    }
    if profile != 1 {
        b.put(u64::from(c.mono_chrome), 1);
    }
    let cp = code_of(ColorPrimaries::from_u8, &c.color_primaries);
    let tc = code_of(
        TransferCharacteristics::from_u8,
        &c.transfer_characteristics,
    );
    let mc = code_of(MatrixCoefficients::from_u8, &c.matrix_coefficients);
    let described = (cp, tc, mc) != (2, 2, 2);
    b.put(u64::from(described), 1);
    if described {
        b.put(cp, 8).put(tc, 8).put(mc, 8);
    }
    if c.mono_chrome {
        b.put(u64::from(c.color_range), 1);
    } else if (cp, tc, mc) != (1, 13, 0) {
        b.put(u64::from(c.color_range), 1);
        if profile == 2 && c.bit_depth == 12 {
            b.put(u64::from(c.subsampling_x), 1);
            if c.subsampling_x {
                b.put(u64::from(c.subsampling_y), 1);
            }
        }
        if c.subsampling_x && c.subsampling_y {
            b.put(c.chroma_sample_position as u64, 2);
        }
    }
    if !c.mono_chrome {
        b.put(u64::from(c.separate_uv_delta_q), 1);
    }
    b.put(u64::from(h.film_grain_params_present), 1);
    b
}

/// Writing a parsed header and parsing it again gives the same header.
fn assert_rewrites_to_itself(h: &SequenceHeader, what: &str) {
    let again = parse_sequence_header(&write_seq(h).bytes())
        .unwrap_or_else(|e| panic!("{what}: rewritten header does not parse: {e}"));
    assert_eq!(format!("{again:?}"), format!("{h:?}"), "{what}");
}

/// The sequence header OBU payload of every test clip.
fn real_sequence_headers() -> Vec<(&'static str, Vec<u8>)> {
    CLIPS
        .iter()
        .map(|&name| {
            let raw = extract_obu_data(&test_clip(name)).unwrap();
            let obus = parse_all_obus(&raw).unwrap();
            let seq = obus
                .iter()
                .find(|o| o.header.obu_type == ObuType::SequenceHeader)
                .unwrap();
            (name, seq.payload.to_vec())
        })
        .collect()
}

/// Differential: the independent writer reproduces each real header bit for bit (the encoder's
/// own coding), so every field the parser returns is the one the encoder wrote.
#[test]
fn real_sequence_headers_rewrite_bit_for_bit() {
    for (name, payload) in real_sequence_headers() {
        let h = parse_sequence_header(&payload).unwrap();
        let bits = write_seq(&h);
        let coded: Vec<bool> = (0..bits.0.len())
            .map(|i| payload[i / 8] >> (7 - i % 8) & 1 == 1)
            .collect();
        assert_eq!(bits.0, coded, "{name}");
        // trailing_bits(): a one, then zeros to the byte end.
        assert!(payload.len() * 8 > bits.0.len(), "{name}");
        assert!(
            payload[bits.0.len() / 8] >> (7 - bits.0.len() % 8) & 1 == 1,
            "{name}"
        );
    }
}

/// Error injection: every single-bit flip of every real header parses (to a header that writes
/// back to itself) or fails, never panics; every cut before the last coded bit fails.
#[test]
fn real_sequence_headers_under_every_bit_flip_and_cut() {
    for (name, payload) in real_sequence_headers() {
        let coded_bits = write_seq(&parse_sequence_header(&payload).unwrap()).0.len();
        let mut parsed = 0;
        for bit in 0..payload.len() * 8 {
            let mut flipped = payload.clone();
            flipped[bit / 8] ^= 0x80 >> (bit % 8);
            if let Ok(h) = parse_sequence_header(&flipped) {
                assert_rewrites_to_itself(&h, &format!("{name} bit {bit}"));
                parsed += 1;
            }
        }
        // Flipping a trailing bit leaves the header as it was.
        assert!(parsed >= payload.len() * 8 - coded_bits, "{name}");
        for len in 0..coded_bits.div_ceil(8) {
            assert!(
                parse_sequence_header(&payload[..len]).is_err(),
                "{name} cut at {len}"
            );
        }
    }
}

/// Metamorphic: flipping `film_grain_params_present` (the last coded bit) changes that field
/// and nothing else.
#[test]
fn flipping_the_last_coded_bit_toggles_only_film_grain_params_present() {
    for (name, payload) in real_sequence_headers() {
        let h = parse_sequence_header(&payload).unwrap();
        let last = write_seq(&h).0.len() - 1;
        let mut flipped = payload.clone();
        flipped[last / 8] ^= 0x80 >> (last % 8);
        let mut g = parse_sequence_header(&flipped).unwrap();
        assert_ne!(
            g.film_grain_params_present, h.film_grain_params_present,
            "{name}"
        );
        g.film_grain_params_present = h.film_grain_params_present;
        assert_eq!(format!("{g:?}"), format!("{h:?}"), "{name}");
    }
}

proptest! {
    #![proptest_config(config(512))]

    /// Any bytes that parse as a sequence header write back to the same header.
    #[test]
    fn any_parsed_sequence_header_rewrites_to_itself(
        data in proptest::collection::vec(any::<u8>(), 0..64),
    ) {
        if let Ok(h) = parse_sequence_header(&data) {
            assert_rewrites_to_itself(&h, "random");
        }
    }
}

bitvue_test_alloc::install!();
