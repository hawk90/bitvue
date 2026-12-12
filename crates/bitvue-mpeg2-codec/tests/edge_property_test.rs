//! Edge cases, truncation and properties of the MPEG-2 parsers (#906).
//!
//! Headers are written bit by bit from the ISO/IEC 13818-2 §6.2 syntax tables (`common::W`):
//! boundary values of every range-checked field, every truncation of every header and of the real
//! clips, writer → parser round trips over random field values, arbitrary bytes, and the
//! `parse_mpeg2` start-code state machine (orphan extensions and slices, sequence end, a picture
//! header that does not parse).

bitvue_test_alloc::install!();

mod common;

use bitvue_mpeg2_codec::picture::{parse_picture_coding_extension, PictureStructure};
use bitvue_mpeg2_codec::{
    find_start_codes, gop, parse_mpeg2, parse_mpeg2_quick, picture, sequence, slice, BitReader,
    ChromaFormat, GopHeader, PictureCodingExtension, PictureHeader, PictureType, SequenceExtension,
    SequenceHeader, StartCodeType,
};
use common::*;
use proptest::prelude::*;

const CLIPS: [&[u8]; 5] = [
    include_bytes!("../../../test_data/mpeg2_ffmpeg_64x32_ibp.m2v"),
    include_bytes!("../../../test_data/mpeg2_ffmpeg_64x48_422_interlaced.m2v"),
    include_bytes!("../../../test_data/mpeg2_ffmpeg_4112x16.m2v"),
    include_bytes!("../../../test_data/mpeg2_ffmpeg_16x2832.m2v"),
    include_bytes!("../../../test_data/mpeg1_ffmpeg_48x32.m1v"),
];

fn seq(h: u16, v: u16) -> SequenceHeader {
    SequenceHeader {
        horizontal_size_value: h,
        vertical_size_value: v,
        aspect_ratio_information: 3,
        frame_rate_code: 5,
        bit_rate_value: 0x2_AAAA,
        vbv_buffer_size_value: 0x155,
        constrained_parameters_flag: true,
        load_intra_quantiser_matrix: false,
        intra_quantiser_matrix: None,
        load_non_intra_quantiser_matrix: false,
        non_intra_quantiser_matrix: None,
    }
}

fn seq_ext() -> SequenceExtension {
    SequenceExtension {
        profile_and_level_indication: 0x48,
        progressive_sequence: true,
        chroma_format: ChromaFormat::Yuv420,
        horizontal_size_extension: 0,
        vertical_size_extension: 0,
        bit_rate_extension: 0,
        vbv_buffer_size_extension: 0,
        low_delay: false,
        frame_rate_extension_n: 0,
        frame_rate_extension_d: 0,
    }
}

fn pic(t: PictureType, tr: u16) -> PictureHeader {
    let inter = matches!(t, PictureType::P | PictureType::B);
    let b = t == PictureType::B;
    PictureHeader {
        temporal_reference: tr,
        picture_coding_type: t,
        vbv_delay: 0xFFFF,
        full_pel_forward_vector: inter.then_some(false),
        forward_f_code: inter.then_some(7),
        full_pel_backward_vector: b.then_some(false),
        backward_f_code: b.then_some(7),
        extra_information_count: 0,
    }
}

fn pce(composite: bool) -> PictureCodingExtension {
    PictureCodingExtension {
        f_code_00: 1,
        f_code_01: 2,
        f_code_10: 3,
        f_code_11: 4,
        intra_dc_precision: 3,
        picture_structure: PictureStructure::BottomField,
        top_field_first: true,
        frame_pred_frame_dct: false,
        concealment_motion_vectors: true,
        q_scale_type: false,
        intra_vlc_format: true,
        alternate_scan: false,
        repeat_first_field: true,
        chroma_420_type: false,
        progressive_frame: true,
        composite_display_flag: composite,
        v_axis: composite.then_some(true),
        field_sequence: composite.then_some(5),
        sub_carrier: composite.then_some(false),
        burst_amplitude: composite.then_some(0x55),
        sub_carrier_phase: composite.then_some(0xA5),
    }
}

/// A slice header byte: quantiser_scale_code `c`, no slice extension, extra_bit_slice 0.
const fn qsc(c: u8) -> u8 {
    c << 3
}

/// A start code followed by `payload`.
fn unit(code: u8, payload: &[u8]) -> Vec<u8> {
    let mut v = vec![0, 0, 1, code];
    v.extend_from_slice(payload);
    v
}

fn bytes(f: impl FnOnce(&mut W)) -> Vec<u8> {
    let mut w = W::new();
    f(&mut w);
    w.bytes()
}

// The parsed structs derive neither PartialEq nor Eq: compare through Debug.
fn dbg<T: std::fmt::Debug>(v: &T) -> String {
    format!("{v:?}")
}

// ── boundary values ──────────────────────────────────────────────────────────

#[test]
fn sequence_size_value_limits() {
    // horizontal/vertical_size_value: 12 bits, 0 rejected (the only range check), 1 and 4095 kept.
    for (h, v, ok) in [
        (0, 16, false),
        (16, 0, false),
        (1, 1, true),
        (4095, 4095, true),
        (1, 4095, true),
        (4095, 1, true),
    ] {
        let d = bytes(|w| write_sequence_header(w, &seq(h, v)));
        let r = sequence::parse_sequence_header(&d);
        assert_eq!(r.is_ok(), ok, "{h}x{v}: {r:?}");
        if let Ok(s) = r {
            assert_eq!((s.horizontal_size_value, s.vertical_size_value), (h, v));
        }
    }
}

#[test]
fn dimensions_combine_the_size_extensions() {
    // horizontal_size = ext << 12 | value: 2-bit extensions reach 16383.
    for (hv, he, vv, ve, want) in [
        (1u16, 0u8, 1u16, 0u8, (1, 1)),
        (4095, 3, 4095, 3, (16383, 16383)),
        (16, 1, 2832 - 2048, 0, (4112, 784)),
        (1, 2, 1, 1, (8193, 4097)),
    ] {
        let mut ext = seq_ext();
        (ext.horizontal_size_extension, ext.vertical_size_extension) = (he, ve);
        let mut d = unit(0xB3, &bytes(|w| write_sequence_header(w, &seq(hv, vv))));
        d.extend(unit(0xB5, &bytes(|w| write_sequence_extension(w, &ext))));
        let s = parse_mpeg2(&d).unwrap();
        assert_eq!(s.dimensions(), Some(want));
        let q = parse_mpeg2_quick(&d).unwrap();
        assert_eq!((q.width, q.height), (Some(want.0), Some(want.1)));
    }
}

#[test]
fn frame_rate_and_aspect_tables() {
    let mut s = seq(16, 16);
    let rates = [0.0, 23.976, 24.0, 25.0, 29.97, 30.0, 50.0, 59.94, 60.0];
    for (code, want) in rates.iter().enumerate() {
        s.frame_rate_code = code as u8;
        assert_eq!(s.frame_rate(), *want, "code {code}");
    }
    s.frame_rate_code = 0;
    assert_eq!(s.frame_rate_string(), "forbidden");
    s.frame_rate_code = 8;
    assert_eq!(s.frame_rate_string(), "60");
    for (code, want) in ["forbidden", "1:1 (Square)", "4:3", "16:9", "2.21:1"]
        .iter()
        .enumerate()
    {
        s.aspect_ratio_information = code as u8;
        assert_eq!(s.aspect_ratio_string(), *want);
    }
}

#[test]
fn every_4_bit_code_has_a_table_entry() {
    // frame_rate_code and aspect_ratio_information are 4-bit fields: every value is looked up
    // without going past the tables.
    let mut s = seq(16, 16);
    for code in 0..16 {
        s.frame_rate_code = code;
        s.aspect_ratio_information = code;
        assert!(s.frame_rate() >= 0.0);
        assert!(!s.frame_rate_string().is_empty());
        assert!(!s.aspect_ratio_string().is_empty());
    }
}

#[test]
fn reserved_frame_rate_and_aspect_codes_are_not_a_real_value() {
    // Table 6-4 frame_rate_code 9..=15 and table 6-3 aspect_ratio_information 5..=15 are
    // reserved; they are reported as 60 fps and 2.21:1.
    let mut s = seq(16, 16);
    for code in 9..=15 {
        s.frame_rate_code = code;
        assert_ne!(s.frame_rate(), 60.0, "frame_rate_code {code}");
        s.aspect_ratio_information = code;
        assert_ne!(s.aspect_ratio_string(), "2.21:1", "aspect {code}");
    }
}

#[test]
fn every_frame_rate_code_and_aspect_code() {
    // Table 6-4: 0 forbidden, 1..=8 a rate, 9..=15 reserved. Table 6-3: 0 forbidden, 1..=4 a ratio,
    // 5..=15 reserved. The stream-level frame_rate is None for forbidden and reserved codes, in
    // both the full and the quick parse.
    let rates = [
        "forbidden",
        "23.976 (24000/1001)",
        "24",
        "25",
        "29.97 (30000/1001)",
        "30",
        "50",
        "59.94 (60000/1001)",
        "60",
    ];
    let aspects = ["forbidden", "1:1 (Square)", "4:3", "16:9", "2.21:1"];
    for code in 0u8..16 {
        let mut h = seq(16, 16);
        h.frame_rate_code = code;
        h.aspect_ratio_information = code;
        let valid_rate = (1..=8).contains(&code);
        assert_eq!(h.frame_rate() > 0.0, valid_rate, "frame_rate_code {code}");
        assert_eq!(
            h.frame_rate_string(),
            rates.get(code as usize).copied().unwrap_or("reserved")
        );
        assert_eq!(
            h.aspect_ratio_string(),
            aspects.get(code as usize).copied().unwrap_or("reserved")
        );
        let mut d = unit(0xB3, &bytes(|w| write_sequence_header(w, &h)));
        d.extend(unit(
            0xB5,
            &bytes(|w| write_sequence_extension(w, &seq_ext())),
        ));
        let st = parse_mpeg2(&d).unwrap();
        let want = valid_rate.then(|| h.frame_rate());
        assert_eq!(st.frame_rate(), want, "frame_rate_code {code}");
        assert_eq!(parse_mpeg2_quick(&d).unwrap().frame_rate, want);
        assert_eq!(st.aspect_ratio(), Some(h.aspect_ratio_string()));
    }
}

#[test]
fn mpeg1_aspect_ratio_is_the_pel_aspect_ratio() {
    // ISO/IEC 11172-2 §2.4.3.2: without a sequence extension aspect_ratio_information is
    // pel_aspect_ratio, 14 values, 15 reserved; with one it is table 6-3.
    let pel = [
        "forbidden",
        "1.0000",
        "0.6735",
        "0.7031 (16:9, 625 lines)",
        "0.7615",
        "0.8055",
        "0.8437 (16:9, 525 lines)",
        "0.8935",
        "0.9157 (CCIR 601, 625 lines)",
        "0.9815",
        "1.0255",
        "1.0695",
        "1.0950 (CCIR 601, 525 lines)",
        "1.1575",
        "1.2015",
        "reserved",
    ];
    for (code, want) in pel.iter().enumerate() {
        let mut h = seq(16, 16);
        h.aspect_ratio_information = code as u8;
        assert_eq!(h.pel_aspect_ratio_string(), *want);
        let d = unit(0xB3, &bytes(|w| write_sequence_header(w, &h)));
        assert_eq!(parse_mpeg2(&d).unwrap().aspect_ratio(), Some(*want));
    }
    // The MPEG-1 clip: pel_aspect_ratio 1 (ffprobe sample_aspect_ratio 1:1).
    assert_eq!(
        parse_mpeg2(CLIPS[4]).unwrap().aspect_ratio(),
        Some("1.0000")
    );
}

#[test]
fn every_profile_and_level_byte() {
    // Table 8-1: escape(1) profile(3) level(4). Escape 0: profiles of table 8-2 (1..=5), levels of
    // table 8-4 (4, 6, 8, 10). Escape 1: only the combinations of table 8-3.
    let profiles = [
        "Unknown",
        "High",
        "Spatially Scalable",
        "SNR Scalable",
        "Main",
        "Simple",
        "Unknown",
        "Unknown",
    ];
    let level = |l: u8| match l {
        4 => "High",
        6 => "High 1440",
        8 => "Main",
        10 => "Low",
        _ => "Unknown",
    };
    let escaped = |b: u8| match b {
        0x82 => ("4:2:2", "High"),
        0x85 => ("4:2:2", "Main"),
        0x8A => ("Multi-view", "High"),
        0x8B => ("Multi-view", "High 1440"),
        0x8D => ("Multi-view", "Main"),
        0x8E => ("Multi-view", "Low"),
        _ => ("Unknown", "Unknown"),
    };
    let mut e = seq_ext();
    for b in 0..=255u8 {
        e.profile_and_level_indication = b;
        let want = if b & 0x80 == 0 {
            (profiles[(b >> 4) as usize], level(b & 0x0F))
        } else {
            escaped(b)
        };
        assert_eq!((e.profile_name(), e.level_name()), want, "{b:#04x}");
        assert_eq!(e.escape_bit(), b >= 0x80);
        assert_eq!(
            (e.profile_identification(), e.level_identification()),
            ((b >> 4) & 7, b & 0x0F)
        );
        let mut d = unit(0xB3, &bytes(|w| write_sequence_header(w, &seq(16, 16))));
        d.extend(unit(0xB5, &bytes(|w| write_sequence_extension(w, &e))));
        assert_eq!(
            parse_mpeg2(&d).unwrap().profile_level(),
            Some(((b >> 4) & 7, b & 0x0F)),
            "{b:#04x}"
        );
    }
}

// ── bit_rate (#1000) ─────────────────────────────────────────────────────────

#[test]
fn bit_rate_with_and_without_the_extension() {
    // §6.3.3/§6.3.5: (bit_rate_extension << 18 | bit_rate_value) * 400, the 30-bit maximum
    // (2^30 - 1) * 400 does not fit a u32.
    for (value, ext, want) in [
        (0u32, 0u16, Some(0u64)),
        (1, 0, Some(400)),
        (0x3FFFF, 0, Some(0x3FFFF * 400)),
        (0, 1, Some((1 << 18) * 400)),
        (37856, 1, Some(120_000_000)),
        (0x3FFFF, 0xFFF, Some(((1u64 << 30) - 1) * 400)),
    ] {
        let mut h = seq(16, 16);
        h.bit_rate_value = value;
        let mut e = seq_ext();
        e.bit_rate_extension = ext;
        let mut d = unit(0xB3, &bytes(|w| write_sequence_header(w, &h)));
        d.extend(unit(0xB5, &bytes(|w| write_sequence_extension(w, &e))));
        assert_eq!(parse_mpeg2(&d).unwrap().bit_rate(), want, "{value} {ext}");
        assert_eq!(parse_mpeg2_quick(&d).unwrap().bit_rate, want);
        // Without the extension (MPEG-1) the extension bits are not there.
        let d = unit(0xB3, &bytes(|w| write_sequence_header(w, &h)));
        let want = Some(value as u64 * 400);
        assert_eq!(parse_mpeg2(&d).unwrap().bit_rate(), want);
        assert_eq!(parse_mpeg2_quick(&d).unwrap().bit_rate, want);
    }
}

// ── slice_vertical_position_extension / priority_breakpoint (#999) ───────────

/// A sequence of height `height`, one I picture and slices at `(start code, ext, qsc)`,
/// with the slice_vertical_position_extension written when `write_ext`.
fn tall_stream(height: u32, slices: &[(u8, u8, u8)], write_ext: bool) -> Vec<u8> {
    let mut e = seq_ext();
    e.vertical_size_extension = (height >> 12) as u8;
    let mut d = unit(
        0xB3,
        &bytes(|w| write_sequence_header(w, &seq(16, (height & 0xFFF) as u16))),
    );
    d.extend(unit(0xB5, &bytes(|w| write_sequence_extension(w, &e))));
    d.extend(unit(
        0x00,
        &bytes(|w| write_picture_header(w, &pic(PictureType::I, 0), &[])),
    ));
    for &(code, ext, q) in slices {
        d.extend(unit(
            code,
            &bytes(|w| {
                if write_ext {
                    w.u(3, ext.into());
                }
                w.u(5, q.into()).u(1, 0);
            }),
        ));
    }
    d
}

#[test]
fn slice_vertical_position_extension_at_the_2800_boundary() {
    // §6.2.4: present only when vertical_size > 2800, so 2800 has none and 2801 / 2816 / 4097
    // (vertical_size_extension 1; a multiple of 4096 is not allowed, §6.3.3) do. 2816 = 176 macroblock rows: the last is row 175 = ext 1,
    // slice_vertical_position 48.
    for (height, has_ext) in [(2800, false), (2801, true), (2816, true), (4097, true)] {
        let slices = [(1u8, 0u8, 7u8), (128, 0, 9), (1, 1, 11), (48, 1, 31)];
        let d = tall_stream(height, &slices, has_ext);
        let s = parse_mpeg2(&d).unwrap();
        assert_eq!(s.dimensions().unwrap().1, height);
        let got: Vec<_> = s.pictures[0]
            .slices
            .iter()
            .map(|sl| {
                (
                    sl.header.slice_vertical_position_extension,
                    sl.header.quantiser_scale_code,
                    sl.mb_row(),
                )
            })
            .collect();
        let want: Vec<_> = slices
            .iter()
            .map(|&(code, ext, q)| {
                let ext = has_ext.then_some(ext);
                let row = ((ext.unwrap_or(0) as u32) << 7) + code as u32 - 1;
                (ext, q, row)
            })
            .collect();
        assert_eq!(got, want, "height {height}");
        assert_eq!(
            s.sequence_headers[0].slice_context().vertical_size,
            height,
            "height {height}"
        );
    }
}

#[test]
fn slice_header_reads_extension_then_priority_breakpoint() {
    use bitvue_mpeg2_codec::SliceContext;
    // slice_vertical_position_extension u(3), priority_breakpoint u(7), quantiser_scale_code u(5).
    let d = bytes(|w| {
        w.u(3, 5).u(7, 0x55).u(5, 19).u(1, 0);
    });
    let ctx = SliceContext {
        vertical_size: 2801,
        data_partitioning: true,
    };
    let h = slice::parse_slice_header_in(&d, &ctx).unwrap();
    assert_eq!(
        (
            h.slice_vertical_position_extension,
            h.priority_breakpoint,
            h.quantiser_scale_code
        ),
        (Some(5), Some(0x55), 19)
    );
    // Each one alone.
    let ctx_dp = SliceContext {
        vertical_size: 2800,
        data_partitioning: true,
    };
    let h = slice::parse_slice_header_in(
        &bytes(|w| {
            w.u(7, 0x7F).u(5, 3).u(1, 0);
        }),
        &ctx_dp,
    )
    .unwrap();
    assert_eq!(
        (
            h.slice_vertical_position_extension,
            h.priority_breakpoint,
            h.quantiser_scale_code
        ),
        (None, Some(0x7F), 3)
    );
    // Truncated inside the extension / the breakpoint: errors, not a misread.
    assert!(slice::parse_slice_header_in(&[], &ctx).is_err());
    assert!(slice::parse_slice_header_in(&[0xFF], &ctx).is_err());
}

#[test]
fn sequence_scalable_extension_data_partitioning_sets_priority_breakpoint() {
    // §6.2.2.5 sequence_scalable_extension: identifier 5, scalable_mode u(2); 00 is data
    // partitioning (table 6-10), the only mode that puts a priority_breakpoint in slice().
    for (mode, pb) in [(0u64, true), (1, false), (2, false), (3, false)] {
        let mut d = unit(0xB3, &bytes(|w| write_sequence_header(w, &seq(16, 16))));
        d.extend(unit(
            0xB5,
            &bytes(|w| write_sequence_extension(w, &seq_ext())),
        ));
        d.extend(unit(
            0xB5,
            &bytes(|w| {
                w.u(4, 5).u(2, mode).u(4, 0);
            }),
        ));
        d.extend(unit(
            0x00,
            &bytes(|w| write_picture_header(w, &pic(PictureType::I, 0), &[])),
        ));
        d.extend(unit(
            0x01,
            &bytes(|w| {
                if pb {
                    w.u(7, 0x2A);
                }
                w.u(5, 13).u(1, 0);
            }),
        ));
        let s = parse_mpeg2(&d).unwrap();
        assert_eq!(s.sequence_headers[0].scalable_mode, Some(mode as u8));
        let h = &s.pictures[0].slices[0].header;
        assert_eq!(h.priority_breakpoint, pb.then_some(0x2A), "mode {mode}");
        assert_eq!(h.quantiser_scale_code, 13, "mode {mode}");
    }
    // One byte holds the identifier and scalable_mode; an empty extension is not one.
    let mut d = unit(0xB3, &bytes(|w| write_sequence_header(w, &seq(16, 16))));
    d.extend(unit(0xB5, &[0x50]));
    d.extend(unit(
        0x00,
        &bytes(|w| write_picture_header(w, &pic(PictureType::I, 0), &[])),
    ));
    assert_eq!(
        parse_mpeg2(&d).unwrap().sequence_headers[0].scalable_mode,
        Some(0)
    );
    let mut d = unit(0xB3, &bytes(|w| write_sequence_header(w, &seq(16, 16))));
    d.extend(unit(0xB5, &[]));
    assert_eq!(
        parse_mpeg2(&d).unwrap().sequence_headers[0].scalable_mode,
        None
    );
}

#[test]
fn profile_and_level_names() {
    let mut e = seq_ext();
    for (pl, p, l) in [
        (0x14, "High", "High"),
        (0x26, "Spatially Scalable", "High 1440"),
        (0x38, "SNR Scalable", "Main"),
        (0x48, "Main", "Main"),
        (0x5A, "Simple", "Low"),
        (0x00, "Unknown", "Unknown"),
        (0x6F, "Unknown", "Unknown"),
        (0x47, "Main", "Unknown"),
    ] {
        e.profile_and_level_indication = pl;
        assert_eq!((e.profile_name(), e.level_name()), (p, l), "{pl:#x}");
    }
}

#[test]
fn quantiser_scale_tables_at_their_ends() {
    let mut h = slice::parse_slice_header(&[qsc(1)]).unwrap();
    assert_eq!(h.quantiser_scale_code, 1);
    assert_eq!((h.quantiser_scale(false), h.quantiser_scale(true)), (2, 1));
    h.quantiser_scale_code = 31;
    assert_eq!(
        (h.quantiser_scale(false), h.quantiser_scale(true)),
        (62, 112)
    );
    h.quantiser_scale_code = 0;
    assert_eq!((h.quantiser_scale(false), h.quantiser_scale(true)), (0, 0));
    // Table 7-6 non-linear: the 8 → 10 and 16 → 24 → 28 steps.
    let q = |c| {
        let mut h = h.clone();
        h.quantiser_scale_code = c;
        h.quantiser_scale(true)
    };
    assert_eq!(
        [q(8), q(9), q(16), q(17), q(24), q(25)],
        [8, 10, 24, 28, 56, 64]
    );
}

#[test]
fn enum_tables_cover_every_raw_value() {
    for v in 0..=255u8 {
        let t = StartCodeType::from_u8(v);
        let want = match v {
            0x00 => "Picture",
            0x01..=0xAF => "Slice",
            0xB0 | 0xB1 | 0xB6 => "Reserved",
            0xB2 => "User Data",
            0xB3 => "Sequence Header",
            0xB4 => "Sequence Error",
            0xB5 => "Extension",
            0xB7 => "Sequence End",
            0xB8 => "GOP",
            _ => "System",
        };
        assert_eq!(t.name(), want, "{v:#x}");
        if let StartCodeType::Slice(p) | StartCodeType::System(p) = t {
            assert_eq!(p, v);
        }
    }
    assert_eq!(
        (0..=4).map(ChromaFormat::from_u8).collect::<Vec<_>>(),
        [
            ChromaFormat::Reserved,
            ChromaFormat::Yuv420,
            ChromaFormat::Yuv422,
            ChromaFormat::Yuv444,
            ChromaFormat::Yuv420
        ]
    );
    let types: Vec<(&str, bool)> = (0..=7)
        .map(|v| {
            let t = PictureType::from_u8(v);
            (t.name(), t.is_intra())
        })
        .collect();
    assert_eq!(
        types,
        [
            ("Forbidden", false),
            ("I", true),
            ("P", false),
            ("B", false),
            ("D", true),
            ("Forbidden", false),
            ("Forbidden", false),
            ("Forbidden", false)
        ]
    );
    let structs: Vec<&str> = (0..=4)
        .map(|v| PictureStructure::from_u8(v).name())
        .collect();
    assert_eq!(
        structs,
        ["Reserved", "Top Field", "Bottom Field", "Frame", "Reserved"]
    );
}

#[test]
fn gop_time_code_formats() {
    let g = |drop, h, m, s, p| GopHeader {
        drop_frame_flag: drop,
        time_code_hours: h,
        time_code_minutes: m,
        marker_bit: true,
        time_code_seconds: s,
        time_code_pictures: p,
        closed_gop: false,
        broken_link: true,
    };
    assert_eq!(g(false, 0, 0, 0, 0).time_code_string(), "00:00:00:00");
    assert_eq!(g(false, 0, 0, 0, 0).total_frames_30fps(), 0);
    // Field maxima: 5-bit hours, 6-bit minutes / seconds / pictures.
    let max = g(true, 31, 63, 63, 63);
    assert_eq!(max.time_code_string(), "31:63:63:63 (drop)");
    assert_eq!(
        max.total_frames_30fps(),
        (31 * 3600 + 63 * 60 + 63) * 30 + 63
    );
    let d = bytes(|w| write_gop(w, &max));
    assert_eq!(dbg(&gop::parse_gop_header(&d).unwrap()), dbg(&max));
}

#[test]
fn slice_header_extension_and_extra_bytes() {
    // quantiser_scale_code 17, intra_slice_flag 1, intra_slice 1, reserved_bits 0x55, then two
    // extra_bit_slice + extra_information_slice bytes and the terminating 0.
    let d = bytes(|w| {
        w.u(5, 17).u(1, 1).u(1, 1).u(7, 0x55);
        w.u(1, 1).u(8, 0xAB).u(1, 1).u(8, 0xCD).u(1, 0);
    });
    let h = slice::parse_slice_header(&d).unwrap();
    assert_eq!(
        (h.quantiser_scale_code, h.intra_slice_flag, h.intra_slice),
        (17, true, true)
    );
    assert_eq!((h.reserved_bits, h.extra_information_count), (0x55, 2));
    // No slice extension: only the terminating extra_bit_slice.
    let h = slice::parse_slice_header(&bytes(|w| {
        w.u(5, 31).u(1, 0);
    }))
    .unwrap();
    assert_eq!((h.quantiser_scale_code, h.intra_slice_flag), (31, false));
    assert_eq!(h.extra_information_count, 0);
    // An extra_bit_slice 1 with its byte cut off is an error (16 bits: 1 bit of the byte left).
    assert!(slice::parse_slice_header(&bytes(|w| {
        w.u(5, 1).u(1, 1).u(1, 0).u(7, 0).u(1, 1).u(1, 0);
    }))
    .is_err());
    // Extra bytes stop at the 1000 cap even when the data goes on.
    let mut w = W::new();
    w.u(5, 1).u(1, 1).u(1, 0).u(7, 0);
    for _ in 0..1100 {
        w.u(1, 1).u(8, 0x11);
    }
    let h = slice::parse_slice_header(&w.bytes()).unwrap();
    assert_eq!(h.extra_information_count, 1000);
}

#[test]
fn picture_header_extra_information_and_cap() {
    let p = pic(PictureType::B, 1023);
    let d = bytes(|w| write_picture_header(w, &p, &[1, 2, 3]));
    let got = picture::parse_picture_header(&d).unwrap();
    assert_eq!(got.extra_information_count, 3);
    assert_eq!(
        (got.temporal_reference, got.backward_f_code),
        (1023, Some(7))
    );
    let extra = vec![0x5A; 1100];
    let d = bytes(|w| write_picture_header(w, &pic(PictureType::I, 0), &extra));
    let got = picture::parse_picture_header(&d).unwrap();
    assert_eq!(got.extra_information_count, 1000);
    // D pictures (MPEG-1) and forbidden types carry no f_codes.
    for t in [PictureType::D, PictureType::Forbidden] {
        let d = bytes(|w| write_picture_header(w, &pic(t, 5), &[]));
        let got = picture::parse_picture_header(&d).unwrap();
        assert_eq!(got.picture_coding_type, t);
        assert!(got.forward_f_code.is_none() && got.backward_f_code.is_none());
    }
}

// ── truncation ───────────────────────────────────────────────────────────────

/// Every byte prefix of `full` parses to an error or to the full value; prefixes shorter than
/// `need` bytes are errors.
fn check_truncation<T: std::fmt::Debug, E>(
    full: &[u8],
    need: usize,
    parse: impl Fn(&[u8]) -> Result<T, E>,
) {
    let whole = dbg(&parse(full).ok().expect("full header parses"));
    for k in 0..full.len() {
        match parse(&full[..k]) {
            Ok(v) => {
                assert!(k >= need, "prefix {k} < {need} parsed");
                assert_eq!(dbg(&v), whole, "prefix {k}");
            }
            Err(_) => assert!(k < need, "prefix {k} >= {need} failed"),
        }
    }
}

#[test]
fn every_truncated_header_is_an_error() {
    let mut s = seq(720, 576);
    s.load_intra_quantiser_matrix = true;
    s.intra_quantiser_matrix = Some((1..=64).collect());
    s.load_non_intra_quantiser_matrix = true;
    s.non_intra_quantiser_matrix = Some((100..164).collect());
    // 63 + 512 + 1 + 512 bits: 136 bytes.
    let d = bytes(|w| write_sequence_header(w, &s));
    check_truncation(&d, 136, sequence::parse_sequence_header);
    let d = bytes(|w| write_sequence_header(w, &seq(16, 16)));
    check_truncation(&d, 8, sequence::parse_sequence_header);
    let d = bytes(|w| write_sequence_extension(w, &seq_ext()));
    check_truncation(&d, 6, sequence::parse_sequence_extension);
    let d = bytes(|w| {
        write_gop(
            w,
            &GopHeader {
                drop_frame_flag: true,
                time_code_hours: 23,
                time_code_minutes: 59,
                marker_bit: true,
                time_code_seconds: 59,
                time_code_pictures: 29,
                closed_gop: true,
                broken_link: false,
            },
        )
    });
    check_truncation(&d, 4, gop::parse_gop_header);
    let d = bytes(|w| write_pce(w, &pce(false)));
    check_truncation(&d, 5, parse_picture_coding_extension);
    let d = bytes(|w| write_pce(w, &pce(true)));
    check_truncation(&d, 7, parse_picture_coding_extension);
}

#[test]
fn truncated_picture_header_keeps_the_fixed_part() {
    // The fixed part is 29 / 33 / 37 bits for I / P / B; the extra_bit_picture loop stops at the
    // end of the data, so a prefix holding the fixed part parses to the same fixed fields.
    for (t, fixed_bits) in [
        (PictureType::I, 29),
        (PictureType::P, 33),
        (PictureType::B, 37),
    ] {
        let p = pic(t, 513);
        let d = bytes(|w| write_picture_header(w, &p, &[0xFF, 0x00]));
        let need = (fixed_bits as usize).div_ceil(8);
        for k in 0..=d.len() {
            match picture::parse_picture_header(&d[..k]) {
                Ok(h) => {
                    assert!(k >= need, "{t:?} prefix {k}");
                    assert_eq!(
                        (h.temporal_reference, h.picture_coding_type, h.vbv_delay),
                        (513, t, 0xFFFF)
                    );
                    assert_eq!(
                        (h.forward_f_code, h.backward_f_code),
                        (p.forward_f_code, p.backward_f_code)
                    );
                    assert!(h.extra_information_count <= 2);
                }
                Err(_) => assert!(k < d.len(), "{t:?} full header failed"),
            }
        }
    }
}

#[test]
fn every_prefix_of_every_clip_is_a_prefix_of_the_full_parse() {
    for clip in CLIPS {
        let full = parse_mpeg2(clip).unwrap();
        let key = |p: &bitvue_mpeg2_codec::ParsedPicture| {
            (p.offset, p.temporal_reference, p.picture_type)
        };
        for k in 0..=clip.len() {
            let s = parse_mpeg2(&clip[..k]).unwrap();
            let _ = parse_mpeg2_quick(&clip[..k]).unwrap();
            // Every picture but the last (cut short) is the full parse's, with all its slices.
            let n = s.pictures.len();
            assert!(n <= full.pictures.len(), "prefix {k}");
            for (i, (a, b)) in s.pictures.iter().zip(&full.pictures).enumerate() {
                assert_eq!(key(a), key(b), "prefix {k} picture {i}");
                if i + 1 < n {
                    assert_eq!(a.slices.len(), b.slices.len(), "prefix {k} picture {i}");
                }
            }
            assert!(s.sequence_headers.len() <= full.sequence_headers.len());
            assert!(s.gop_headers.len() <= full.gop_headers.len());
            for (a, b) in s.start_codes.iter().zip(&full.start_codes) {
                assert_eq!(a.0, b.0);
            }
        }
    }
}

// ── parse_mpeg2 state machine ────────────────────────────────────────────────

#[test]
fn orphan_extensions_and_slices_are_ignored() {
    let ext = bytes(|w| write_sequence_extension(w, &seq_ext()));
    let pce_b = bytes(|w| write_pce(w, &pce(false)));
    let slice_b = [qsc(2)];
    let mut d = unit(0xB5, &ext); // sequence extension before any sequence header
    d.extend(unit(0xB5, &pce_b)); // picture coding extension before any picture
    d.extend(unit(0x01, &slice_b)); // slice before any picture
    d.extend(unit(0xB5, &[0x20, 0, 0, 0])); // sequence display extension (id 2)
    d.extend(unit(0xB2, b"user")); // user data
    d.extend(unit(0xB4, &[0])); // sequence error
    d.extend(unit(0xB9, &[0])); // system start code
    let s = parse_mpeg2(&d).unwrap();
    assert!(s.sequence_headers.is_empty() && s.pictures.is_empty());
    assert_eq!(s.start_codes.len(), 7);
    let q = parse_mpeg2_quick(&d).unwrap();
    assert!(!q.is_mpeg2 && q.width.is_none() && q.total_frames == 0);
}

#[test]
fn sequence_end_flushes_and_a_broken_picture_drops_its_slices() {
    let p_i = bytes(|w| write_picture_header(w, &pic(PictureType::I, 0), &[]));
    let p_p = bytes(|w| write_picture_header(w, &pic(PictureType::P, 1), &[]));
    let mut d = unit(0xB3, &bytes(|w| write_sequence_header(w, &seq(32, 32))));
    d.extend(unit(
        0xB5,
        &bytes(|w| write_sequence_extension(w, &seq_ext())),
    ));
    d.extend(unit(0x00, &p_i));
    d.extend(unit(0xB5, &bytes(|w| write_pce(w, &pce(true)))));
    d.extend(unit(0x01, &[qsc(3)]));
    d.extend(unit(0x02, &[qsc(4)]));
    d.extend(unit(0xB7, &[])); // sequence end with nothing after it
    d.extend(unit(0x00, &[0x00])); // a picture header cut short: not a picture
    d.extend(unit(0x01, &[qsc(5)])); // its slice is not attached to picture 0
    d.extend(unit(0x00, &p_p));
    d.extend(unit(0x03, &[qsc(6)]));
    d.extend(unit(0xB7, &[0xFF]));
    // After a sequence end with a payload, a stray slice and picture coding extension belong to
    // no picture.
    d.extend(unit(0x04, &[qsc(7)]));
    d.extend(unit(0xB5, &bytes(|w| write_pce(w, &pce(false)))));
    let s = parse_mpeg2(&d).unwrap();
    assert_eq!(s.sequence_headers.len(), 1);
    assert!(s.sequence_headers[0].extension.is_some());
    assert_eq!(s.pictures.len(), 2);
    let p0 = &s.pictures[0];
    assert_eq!(p0.picture_type, PictureType::I);
    assert_eq!(dbg(p0.coding_extension.as_ref().unwrap()), dbg(&pce(true)));
    let qs: Vec<(u8, u8)> = p0
        .slices
        .iter()
        .map(|s| (s.slice_vertical_position, s.header.quantiser_scale_code))
        .collect();
    assert_eq!(qs, [(1, 3), (2, 4)]);
    let p1 = &s.pictures[1];
    assert_eq!(
        (p1.picture_type, p1.temporal_reference),
        (PictureType::P, 1)
    );
    assert!(p1.coding_extension.is_none());
    assert_eq!(p1.slices.len(), 1);
    assert_eq!(p1.slices[0].header.quantiser_scale_code, 6);
    assert_eq!(s.frame_type_counts(), (1, 1, 0));
}

#[test]
fn sequence_without_gop_is_kept_on_the_first_picture() {
    // GOP headers are optional in MPEG-2: the picture start code finalizes the sequence.
    let mut d = unit(0xB3, &bytes(|w| write_sequence_header(w, &seq(48, 16))));
    d.extend(unit(
        0x00,
        &bytes(|w| write_picture_header(w, &pic(PictureType::I, 0), &[])),
    ));
    // A D picture (MPEG-1 DC-only) is a picture but none of I / P / B.
    d.extend(unit(
        0x00,
        &bytes(|w| write_picture_header(w, &pic(PictureType::D, 1), &[])),
    ));
    let s = parse_mpeg2(&d).unwrap();
    assert_eq!(s.sequence_headers.len(), 1);
    assert!(s.sequence_headers[0].extension.is_none());
    assert_eq!(s.pictures.len(), 2);
    assert_eq!(s.frame_type_counts(), (1, 0, 0));
    let q = parse_mpeg2_quick(&d).unwrap();
    assert_eq!(
        (
            q.total_frames,
            q.i_frame_count,
            q.p_frame_count,
            q.b_frame_count
        ),
        (2, 1, 0, 0)
    );
    assert_eq!(s.bit_rate(), Some(0x2_AAAA * 400));
    assert_eq!(s.profile_level(), None);
    // An invalid sequence header (size 0) is not kept.
    let d = unit(0xB3, &bytes(|w| write_sequence_header(w, &seq(0, 16))));
    assert!(parse_mpeg2(&d).unwrap().sequence_headers.is_empty());
    assert!(parse_mpeg2_quick(&d).unwrap().width.is_none());
}

#[test]
fn quick_parse_keeps_the_first_sequence_only() {
    let mut d = unit(0xB3, &bytes(|w| write_sequence_header(w, &seq(64, 32))));
    d.extend(unit(
        0xB5,
        &bytes(|w| write_sequence_extension(w, &seq_ext())),
    ));
    let mut ext2 = seq_ext();
    ext2.horizontal_size_extension = 1;
    d.extend(unit(
        0xB3,
        &bytes(|w| write_sequence_header(w, &seq(16, 16))),
    ));
    d.extend(unit(0xB5, &bytes(|w| write_sequence_extension(w, &ext2))));
    d.extend(unit(0xB8, &[0, 0, 0, 0]));
    let q = parse_mpeg2_quick(&d).unwrap();
    assert_eq!((q.width, q.height, q.is_mpeg2), (Some(64), Some(32), true));
    assert_eq!(q.gop_count, 1);
    let s = parse_mpeg2(&d).unwrap();
    // The second sequence header replaces the first one, still pending (no GOP or picture yet).
    assert_eq!(s.sequence_headers.len(), 1);
    assert_eq!(s.dimensions(), Some((16 | 1 << 12, 16)));
}

#[test]
fn start_code_scan_gives_up_after_100_mib_without_a_code() {
    // MAX_START_CODE_SCAN_DISTANCE: a code at exactly 100 MiB after the previous one is found,
    // one byte further is not.
    const MAX: usize = 100 * 1024 * 1024;
    let mut d = vec![0xFFu8; MAX + 4];
    d[..4].copy_from_slice(&[0, 0, 1, 0xB3]);
    d[MAX..MAX + 4].copy_from_slice(&[0, 0, 1, 0xB8]);
    let c = find_start_codes(&d);
    assert_eq!(c.iter().map(|(o, _)| *o).collect::<Vec<_>>(), [0, MAX]);
    d[MAX..MAX + 4].fill(0xFF);
    d.push(0xFF);
    d[MAX + 1..MAX + 5].copy_from_slice(&[0, 0, 1, 0xB8]);
    let c = find_start_codes(&d);
    assert_eq!(c.iter().map(|(o, _)| *o).collect::<Vec<_>>(), [0]);
    // The distance runs from the previous code, not from the start of the data.
    d[1 << 20..(1 << 20) + 4].copy_from_slice(&[0, 0, 1, 0xB5]);
    let c = find_start_codes(&d);
    assert_eq!(
        c.iter().map(|(o, _)| *o).collect::<Vec<_>>(),
        [0, 1 << 20, MAX + 1]
    );
}

#[test]
fn start_code_scanning_edges() {
    assert!(find_start_codes(&[]).is_empty());
    assert!(find_start_codes(&[0, 0, 1]).is_empty());
    // A start code in the last four bytes, preceded by zero stuffing.
    let c = find_start_codes(&[0, 0, 0, 0, 1, 0xB7]);
    assert_eq!(c.len(), 1);
    assert_eq!((c[0].0, c[0].1.code_value), (2, 0xB7));
    assert_eq!(c[0].1.code_type, StartCodeType::SequenceEnd);
    // 00 00 01 inside a code's value byte is not re-scanned: the scan resumes after the code.
    let c = find_start_codes(&[0, 0, 1, 0, 0, 1, 0xB3, 0, 0, 1, 0xAF]);
    assert_eq!(
        c.iter()
            .map(|(o, s)| (*o, s.code_value))
            .collect::<Vec<_>>(),
        [(0, 0x00), (7, 0xAF)]
    );
}

#[test]
fn empty_payloads_are_skipped() {
    // Back-to-back start codes and one at the very end: no payload, nothing parsed.
    let mut d = unit(0xB3, &[]);
    d.extend(unit(0xB8, &[]));
    d.extend(unit(0x00, &[]));
    let s = parse_mpeg2(&d).unwrap();
    assert_eq!(s.start_codes.len(), 3);
    assert!(s.sequence_headers.is_empty() && s.gop_headers.is_empty() && s.pictures.is_empty());
    let q = parse_mpeg2_quick(&d).unwrap();
    assert_eq!((q.gop_count, q.total_frames), (0, 0));
}

#[test]
fn bit_reader_wrapper() {
    let d = [0b1010_1100, 0xFF, 0x00, 0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC];
    let mut r = BitReader::new(&d);
    assert_eq!((r.remaining_bits(), r.bit_position()), (72, 0));
    assert!(r.is_byte_aligned() && r.has_more_data());
    assert_eq!(r.peek_bits(4).unwrap(), 0b1010);
    assert_eq!(r.bit_position(), 0, "peek does not consume");
    assert!(r.read_flag().unwrap());
    assert!(!r.read_bit().unwrap());
    assert!(!r.is_byte_aligned());
    r.byte_align();
    assert_eq!(r.bit_position(), 8);
    r.skip_bits(8).unwrap();
    assert_eq!(r.read_bits_u64(56).unwrap(), 0x00_1234_5678_9ABC);
    assert!(!r.has_more_data());
    assert!(r.read_bit().is_err());
    assert!(r.read_bits(1).is_err());
    assert!(r.peek_bits(1).is_err());
    assert!(r.skip_bits(1).is_err());
    assert_eq!(r.inner().position(), 72);
    assert_eq!(r.inner_mut().remaining_bits(), 0);
    // peek_bits(0) is rejected by the core reader.
    assert!(BitReader::new(&d).peek_bits(0).is_err());
}

// ── properties ───────────────────────────────────────────────────────────────

fn arb_seq() -> impl Strategy<Value = SequenceHeader> {
    (
        (1u16..4096, 1u16..4096, 0u8..16, 0u8..16, 0u32..(1 << 18)),
        (0u16..1024, any::<bool>()),
        proptest::option::of(proptest::collection::vec(any::<u8>(), 64)),
        proptest::option::of(proptest::collection::vec(any::<u8>(), 64)),
    )
        .prop_map(
            |((h, v, a, f, br), (vbv, cpf), intra, non_intra)| SequenceHeader {
                horizontal_size_value: h,
                vertical_size_value: v,
                aspect_ratio_information: a,
                frame_rate_code: f,
                bit_rate_value: br,
                vbv_buffer_size_value: vbv,
                constrained_parameters_flag: cpf,
                load_intra_quantiser_matrix: intra.is_some(),
                intra_quantiser_matrix: intra,
                load_non_intra_quantiser_matrix: non_intra.is_some(),
                non_intra_quantiser_matrix: non_intra,
            },
        )
}

fn arb_ext() -> impl Strategy<Value = SequenceExtension> {
    (
        (any::<u8>(), any::<bool>(), 1u8..4, 0u8..4, 0u8..4),
        (0u16..4096, any::<u8>(), any::<bool>(), 0u8..4, 0u8..32),
    )
        .prop_map(
            |((pl, ps, cf, he, ve), (bre, vbe, ld, n, d))| SequenceExtension {
                profile_and_level_indication: pl,
                progressive_sequence: ps,
                chroma_format: ChromaFormat::from_u8(cf),
                horizontal_size_extension: he,
                vertical_size_extension: ve,
                bit_rate_extension: bre,
                vbv_buffer_size_extension: vbe,
                low_delay: ld,
                frame_rate_extension_n: n,
                frame_rate_extension_d: d,
            },
        )
}

fn arb_pce() -> impl Strategy<Value = PictureCodingExtension> {
    (
        (0u8..16, 0u8..16, 0u8..16, 0u8..16, 0u8..4, 0u8..4),
        proptest::collection::vec(any::<bool>(), 9),
        proptest::option::of((any::<bool>(), 0u8..8, any::<bool>(), 0u8..128, any::<u8>())),
    )
        .prop_map(|((a, b, c, d, dc, ps), f, comp)| PictureCodingExtension {
            f_code_00: a,
            f_code_01: b,
            f_code_10: c,
            f_code_11: d,
            intra_dc_precision: dc,
            picture_structure: PictureStructure::from_u8(ps),
            top_field_first: f[0],
            frame_pred_frame_dct: f[1],
            concealment_motion_vectors: f[2],
            q_scale_type: f[3],
            intra_vlc_format: f[4],
            alternate_scan: f[5],
            repeat_first_field: f[6],
            chroma_420_type: f[7],
            progressive_frame: f[8],
            composite_display_flag: comp.is_some(),
            v_axis: comp.map(|c| c.0),
            field_sequence: comp.map(|c| c.1),
            sub_carrier: comp.map(|c| c.2),
            burst_amplitude: comp.map(|c| c.3),
            sub_carrier_phase: comp.map(|c| c.4),
        })
}

proptest! {
    #[test]
    fn sequence_header_round_trips(s in arb_seq(), tail in any::<u8>()) {
        let mut d = bytes(|w| write_sequence_header(w, &s));
        d.push(tail);
        let got = sequence::parse_sequence_header(&d).unwrap();
        prop_assert_eq!(dbg(&got), dbg(&s));
    }

    #[test]
    fn sequence_extension_round_trips(e in arb_ext()) {
        let d = bytes(|w| write_sequence_extension(w, &e));
        let got = sequence::parse_sequence_extension(&d).unwrap();
        prop_assert_eq!(dbg(&got), dbg(&e));
    }

    #[test]
    fn gop_round_trips(
        drop in any::<bool>(), h in 0u8..32, m in 0u8..64, mk in any::<bool>(),
        s in 0u8..64, p in 0u8..64, c in any::<bool>(), b in any::<bool>(),
    ) {
        let g = GopHeader {
            drop_frame_flag: drop, time_code_hours: h, time_code_minutes: m, marker_bit: mk,
            time_code_seconds: s, time_code_pictures: p, closed_gop: c, broken_link: b,
        };
        let d = bytes(|w| write_gop(w, &g));
        prop_assert_eq!(dbg(&gop::parse_gop_header(&d).unwrap()), dbg(&g));
    }

    #[test]
    fn picture_header_round_trips(
        t in 0u8..8, tr in 0u16..1024, vbv in any::<u16>(),
        fpf in any::<bool>(), ffc in 0u8..8, fpb in any::<bool>(), bfc in 0u8..8,
        extra in proptest::collection::vec(any::<u8>(), 0..4),
    ) {
        let t = PictureType::from_u8(t);
        let inter = matches!(t, PictureType::P | PictureType::B);
        let bp = t == PictureType::B;
        let p = PictureHeader {
            temporal_reference: tr, picture_coding_type: t, vbv_delay: vbv,
            full_pel_forward_vector: inter.then_some(fpf), forward_f_code: inter.then_some(ffc),
            full_pel_backward_vector: bp.then_some(fpb), backward_f_code: bp.then_some(bfc),
            extra_information_count: extra.len() as u32,
        };
        let d = bytes(|w| write_picture_header(w, &p, &extra));
        prop_assert_eq!(dbg(&picture::parse_picture_header(&d).unwrap()), dbg(&p));
    }

    #[test]
    fn picture_coding_extension_round_trips(e in arb_pce()) {
        let d = bytes(|w| write_pce(w, &e));
        prop_assert_eq!(dbg(&parse_picture_coding_extension(&d).unwrap()), dbg(&e));
    }

    #[test]
    fn written_stream_parses_back(
        s in arb_seq(), e in arb_ext(), x in arb_pce(),
        types in proptest::collection::vec(1u8..4, 1..6),
    ) {
        let mut d = unit(0xB3, &bytes(|w| write_sequence_header(w, &s)));
        d.extend(unit(0xB5, &bytes(|w| write_sequence_extension(w, &e))));
        d.extend(unit(0xB8, &[0x00, 0x08, 0x00, 0x40]));
        for (i, &t) in types.iter().enumerate() {
            let p = pic(PictureType::from_u8(t), i as u16);
            d.extend(unit(0x00, &bytes(|w| write_picture_header(w, &p, &[]))));
            d.extend(unit(0xB5, &bytes(|w| write_pce(w, &x))));
            // vertical_size > 2800: slice_vertical_position_extension 0 first (§6.2.4).
            let tall = ((e.vertical_size_extension as u32) << 12 | s.vertical_size_value as u32) > 2800;
            d.extend(unit(0x01, &bytes(|w| {
                if tall {
                    w.u(3, 0);
                }
                w.u(5, 31).u(1, 0);
            })));
        }
        // Escape start-code emulation the writer does not prevent: skip such inputs.
        let expected_codes = 3 + 3 * types.len();
        prop_assume!(find_start_codes(&d).len() == expected_codes);
        let st = parse_mpeg2(&d).unwrap();
        prop_assert_eq!(st.sequence_headers.len(), 1);
        prop_assert_eq!(dbg(&st.sequence_headers[0].header), dbg(&s));
        prop_assert_eq!(dbg(st.sequence_headers[0].extension.as_ref().unwrap()), dbg(&e));
        prop_assert_eq!(st.pictures.len(), types.len());
        for (p, &t) in st.pictures.iter().zip(&types) {
            prop_assert_eq!(p.picture_type, PictureType::from_u8(t));
            prop_assert_eq!(dbg(p.coding_extension.as_ref().unwrap()), dbg(&x));
            prop_assert_eq!(p.slices.len(), 1);
            prop_assert_eq!(p.slices[0].header.quantiser_scale_code, 31);
        }
        let q = parse_mpeg2_quick(&d).unwrap();
        prop_assert_eq!(q.total_frames, types.len());
        prop_assert_eq!(q.width, Some(s.horizontal_size_value as u32 | (e.horizontal_size_extension as u32) << 12));
        let rate = ((e.bit_rate_extension as u64) << 18 | s.bit_rate_value as u64) * 400;
        prop_assert_eq!((q.bit_rate, st.bit_rate()), (Some(rate), Some(rate)));
        prop_assert_eq!(q.frame_rate, st.frame_rate());
    }

    #[test]
    fn arbitrary_bytes_never_panic(data in proptest::collection::vec(any::<u8>(), 0..512)) {
        let _ = parse_mpeg2(&data);
        let _ = parse_mpeg2_quick(&data);
        let _ = sequence::parse_sequence_header(&data);
        let _ = sequence::parse_sequence_extension(&data);
        let _ = gop::parse_gop_header(&data);
        let _ = picture::parse_picture_header(&data);
        let _ = parse_picture_coding_extension(&data);
        let _ = slice::parse_slice_header(&data);
    }

    #[test]
    fn arbitrary_units_never_panic(
        units in proptest::collection::vec(
            (prop_oneof![Just(0x00u8), Just(0x01), Just(0xAF), Just(0xB3), Just(0xB5), Just(0xB7), Just(0xB8)],
             proptest::collection::vec(any::<u8>(), 0..24)),
            0..16),
    ) {
        let mut d = Vec::new();
        for (c, p) in &units {
            d.extend(unit(*c, p));
        }
        let s = parse_mpeg2(&d).unwrap();
        let q = parse_mpeg2_quick(&d).unwrap();
        prop_assert_eq!(q.total_frames, s.pictures.len());
    }
}
