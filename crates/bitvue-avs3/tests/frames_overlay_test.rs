//! AVS3 bit reader, start-code scan, frame extraction, overlays and syntax entries: boundary
//! values, truncation and arbitrary input (#907).
//!
//! The header fields themselves are checked in `spec_header_test.rs` (#1005).

bitvue_test_alloc::install!();

use bitvue_avs3::{
    extract_avs3_frames, extract_ccsao_map, extract_esao_map, extract_qp_grid,
    frame_rate_from_code, parse_i_picture_header, parse_pb_picture_header, parse_sequence_header,
    picture_header_syntax, scan_nal_units, sequence_header_syntax, Avs3Error, Avs3Frame,
    Avs3Profile, BitReader, ChromaFormat, PictureType, Sci, SequenceHeader,
};
use proptest::prelude::*;

const FIXTURE: &[u8] = include_bytes!("../../../test_data/avs3_synthetic_main10_352x288.avs3");

// ── bit reader ───────────────────────────────────────────────────────────────

#[test]
fn bit_reader_limits() {
    let d = [0xFF, 0x00, 0xA5, 0x5A, 0x81];
    let mut r = BitReader::new(&d);
    assert_eq!(r.read_bits(0).unwrap(), 0);
    assert_eq!(r.bits_remaining(), 40);
    assert_eq!(r.read_bits(32).unwrap(), 0xFF00_A55A);
    assert_eq!((r.byte_offset(), r.bits_remaining()), (4, 8));
    assert!(matches!(r.read_bits(9), Err(Avs3Error::UnexpectedEof)));
    assert_eq!(r.bits_remaining(), 8, "a failed read consumes nothing");
    assert_eq!(r.peek_bits(8).unwrap(), 0x81);
    assert!(r.read_flag().unwrap());
    r.byte_align();
    assert_eq!((r.byte_offset(), r.bits_remaining()), (5, 0));
    r.byte_align(); // aligned: no move
    assert_eq!(r.byte_offset(), 5);
    assert!(r.read_flag().is_err());
    assert!(r.peek_bits(1).is_err());
    assert_eq!(BitReader::new(&[]).bits_remaining(), 0);
}

#[test]
fn ue_boundaries() {
    // ue(v) codes: 0 "1", 1 "010", 2 "011", 3 "00100", 6 "00111", 7 "0001000".
    let mut w = 0u128;
    let mut n = 0;
    for (code, len) in [
        (1u128, 1),
        (0b010, 3),
        (0b011, 3),
        (0b00100, 5),
        (0b00111, 5),
        (0b0001000, 7),
    ] {
        w = (w << len) | code;
        n += len;
    }
    let pad = (8 - n % 8) % 8;
    let bytes = (w << pad).to_be_bytes();
    let d = &bytes[16 - (n + pad) / 8..];
    let mut r = BitReader::new(d);
    let got: Vec<u32> = (0..6).map(|_| r.read_ue().unwrap()).collect();
    assert_eq!(got, [0, 1, 2, 3, 6, 7]);
    // 31 leading zeros: the largest code, 2^32 - 2.
    let mut d = vec![0u8; 3];
    d.extend([0x01, 0xFF, 0xFF, 0xFF, 0xFE]); // 31 zeros, 1, 31 ones, padding 0
    assert_eq!(BitReader::new(&d).read_ue().unwrap(), u32::MAX - 1);
    // 32 leading zeros is rejected, not wrapped.
    let d = [0u8, 0, 0, 0, 0x80, 0, 0, 0, 0];
    assert!(matches!(
        BitReader::new(&d).read_ue(),
        Err(Avs3Error::BitreaderError(_))
    ));
    // A prefix cut off before its suffix.
    assert!(BitReader::new(&[0x00, 0x01]).read_ue().is_err());
    assert!(BitReader::new(&[]).read_ue().is_err());
}

// ── start codes and enums ────────────────────────────────────────────────────

#[test]
fn sci_covers_every_value() {
    for v in 0..=255u8 {
        let want = match v {
            0x00..=0xAF => Sci::Slice(v),
            0xB0 => Sci::SequenceHeader,
            0xB1 => Sci::SequenceEnd,
            0xB2 => Sci::UserData,
            0xB3 => Sci::IFrame,
            0xB5 => Sci::Extension,
            0xB6 => Sci::PBFrame,
            _ => Sci::Unknown(v),
        };
        assert_eq!(Sci::from(v), want, "{v:#x}");
    }
}

#[test]
fn profile_chroma_and_frame_rate_tables() {
    for (raw, p, depth) in [
        (0x20, Avs3Profile::Main8, 8),
        (0x22, Avs3Profile::Main10, 10),
        (0x30, Avs3Profile::High8, 8),
        (0x32, Avs3Profile::High10, 10),
        (0x00, Avs3Profile::Unknown(0), 8),
        (0xFF, Avs3Profile::Unknown(0xFF), 8),
    ] {
        assert_eq!(Avs3Profile::from(raw), p);
        assert_eq!(p.bit_depth(), depth);
    }
    let cf: Vec<ChromaFormat> = (0..=4).map(ChromaFormat::from).collect();
    assert_eq!(
        cf,
        [
            ChromaFormat::Monochrome,
            ChromaFormat::Yuv420,
            ChromaFormat::Yuv422,
            ChromaFormat::Yuv444,
            ChromaFormat::Yuv420
        ]
    );
    // FFmpeg ff_avs3_frame_rate_tab: 0 forbidden, 1..=13, 14 and 15 reserved.
    let rates: Vec<Option<f64>> = (0..=15).map(frame_rate_from_code).collect();
    assert_eq!(
        rates,
        [
            None,
            Some(24000.0 / 1001.0),
            Some(24.0),
            Some(25.0),
            Some(30000.0 / 1001.0),
            Some(30.0),
            Some(50.0),
            Some(60000.0 / 1001.0),
            Some(60.0),
            Some(100.0),
            Some(120.0),
            Some(200.0),
            Some(240.0),
            Some(300.0),
            None,
            None
        ]
    );
    assert_eq!(frame_rate_from_code(255), None);
}

// ── header length checks ─────────────────────────────────────────────────────

#[test]
fn header_minimum_lengths() {
    // Sequence header: SCI + 4 bytes are required up front; the rest of the header still needs
    // its bits.
    for n in 0..5 {
        assert!(matches!(
            parse_sequence_header(&FIXTURE[3..3 + n]),
            Err(Avs3Error::TooShort { need: 5, have }) if have == n
        ));
    }
    let seq = scan_nal_units(FIXTURE)[0].data;
    // Exactly the minimum passes the length check and runs out of bits instead.
    assert!(matches!(
        parse_sequence_header(&seq[..5]),
        Err(Avs3Error::UnexpectedEof)
    ));
    let full = parse_sequence_header(seq).unwrap();
    for n in 5..seq.len() {
        if let Ok(s) = parse_sequence_header(&seq[..n]) {
            assert_eq!(format!("{s:?}"), format!("{full:?}"), "prefix {n}");
        }
    }
    // Picture headers: SCI + 3 bytes, then the bits of every field.
    let i = scan_nal_units(FIXTURE)[2].data;
    let p = scan_nal_units(FIXTURE)[4].data;
    for n in 0..4 {
        assert!(matches!(
            parse_i_picture_header(&i[..n], &full),
            Err(Avs3Error::TooShort { need: 4, .. })
        ));
        assert!(matches!(
            parse_pb_picture_header(&p[..n], &full),
            Err(Avs3Error::TooShort { need: 4, .. })
        ));
    }
    // The minimum passes the length check and runs out of bits instead.
    assert!(matches!(
        parse_i_picture_header(&i[..4], &full),
        Err(Avs3Error::UnexpectedEof)
    ));
    let fi = parse_i_picture_header(i, &full).unwrap();
    let fp = parse_pb_picture_header(p, &full).unwrap();
    assert_eq!(fp.picture_type, PictureType::P);
    // Every cut before the marker bit is an error.
    for n in 4..i.len() {
        assert!(parse_i_picture_header(&i[..n], &full).is_err(), "I cut {n}");
    }
    for n in 4..p.len() {
        assert!(
            parse_pb_picture_header(&p[..n], &full).is_err(),
            "P cut {n}"
        );
    }
    assert_eq!(fi.picture_type, PictureType::I);
    assert!(!fi.random_access_decodable || fi.picture_type != PictureType::B);
}

#[test]
fn pb_type_bits_and_random_access_flag() {
    // inter_picture_header(): random_access_decodable_flag, bbv_delay(32), then
    // picture_coding_type(2): 1 = P, 2 = B, 0 / 3 rejected. The fixture's P header with the
    // flag and type bits changed.
    let seq = parse_sequence_header(scan_nal_units(FIXTURE)[0].data).unwrap();
    let p = scan_nal_units(FIXTURE)[4].data.to_vec();
    for (ra, ty, want) in [
        (true, 1u8, Some(PictureType::P)),
        (false, 1, Some(PictureType::P)),
        (true, 0, None),
        (true, 3, None),
    ] {
        let mut d = p.clone();
        d[1] = (d[1] & 0x7F) | (u8::from(ra) << 7);
        // picture_coding_type is header bits 33..35: byte 5 (after the SCI) bits 6..5.
        d[5] = (d[5] & 0x9F) | (ty << 5);
        let r = parse_pb_picture_header(&d, &seq);
        assert_eq!(r.as_ref().ok().map(|h| h.picture_type), want, "{ra} {ty}");
        if let Ok(h) = r {
            assert_eq!(h.random_access_decodable, ra);
        }
    }
    // Four bytes are enough for the length check but not for the fields.
    assert!(matches!(
        parse_pb_picture_header(&[0xB6, 0, 0, 0], &seq),
        Err(Avs3Error::UnexpectedEof)
    ));
}

// ── frame extraction ─────────────────────────────────────────────────────────

#[test]
fn fixture_frames() {
    let r = extract_avs3_frames(FIXTURE, 0).unwrap();
    assert_eq!(r.parse_errors, 0);
    assert!(r.sequence_header.is_some());
    let units = scan_nal_units(FIXTURE);
    let pics: Vec<_> = units
        .iter()
        .filter(|u| matches!(u.sci, Sci::IFrame | Sci::PBFrame))
        .collect();
    assert_eq!(r.frames.len(), 3);
    for (i, (f, u)) in r.frames.iter().zip(&pics).enumerate() {
        assert_eq!(f.frame_index, i);
        assert_eq!((f.offset, f.size), (u.offset, u.data.len() + 3));
        assert_eq!(f.data, u.data);
    }
    assert!(r.frames[0].is_key_frame());
    assert_eq!(r.frames[0].frame_type_str(), "I");
    assert!(r.frames[1..].iter().all(|f| !f.is_key_frame()));
    // limit
    assert_eq!(extract_avs3_frames(FIXTURE, 1).unwrap().frames.len(), 1);
    assert_eq!(extract_avs3_frames(FIXTURE, 3).unwrap().frames.len(), 3);
    assert_eq!(extract_avs3_frames(FIXTURE, 9).unwrap().frames.len(), 3);
    assert!(extract_avs3_frames(&[], 0).unwrap().frames.is_empty());
}

#[test]
fn bad_units_count_as_parse_errors_and_the_last_sequence_wins() {
    let mut d = vec![0, 0, 1, 0xB0, 1, 2]; // sequence header too short
    d.extend([0, 0, 1, 0xB3, 9]); // I picture before any sequence header
    d.extend([0, 0, 1, 0xB6, 9]); // P/B picture before any sequence header
    d.extend([0, 0, 1, 0xB5, 0x10, 0x20]); // extension: skipped
    d.extend([0, 0, 1, 0xB7, 0x10]); // video edit / unknown: skipped
    let r = extract_avs3_frames(&d, 0).unwrap();
    assert_eq!((r.frames.len(), r.parse_errors), (0, 3));
    assert!(r.sequence_header.is_none());
    // Two sequence headers: the second one is kept.
    let seq = scan_nal_units(FIXTURE)[0].data;
    let mut two = vec![0, 0, 1];
    two.extend(seq);
    let mut other = seq.to_vec();
    other[2] = 0x40; // level_id
    two.extend([0, 0, 1]);
    two.extend(&other);
    let r = extract_avs3_frames(&two, 0).unwrap();
    assert_eq!(r.sequence_header.unwrap().level, 0x40);
    // The limit stops before later sequence headers are read.
    let mut d = FIXTURE.to_vec();
    d.extend([0, 0, 1]);
    d.extend(&other);
    let r = extract_avs3_frames(&d, 3).unwrap();
    assert_eq!(r.sequence_header.unwrap().level, 0x20);
}

#[test]
fn every_prefix_of_the_fixture_is_a_prefix_of_the_full_parse() {
    let full = extract_avs3_frames(FIXTURE, 0).unwrap();
    for k in 0..=FIXTURE.len() {
        let r = extract_avs3_frames(&FIXTURE[..k], 0).unwrap();
        assert!(r.frames.len() <= full.frames.len(), "prefix {k}");
        for (a, b) in r.frames.iter().zip(&full.frames) {
            assert_eq!(
                (a.offset, a.picture_type, a.qp),
                (b.offset, b.picture_type, b.qp),
                "prefix {k}"
            );
        }
    }
}

// ── overlays ─────────────────────────────────────────────────────────────────

/// The fixture's sequence header (CTU 64) at another size and, if given, another CTU size.
fn seq_ctu(w: u32, h: u32, log2_ctu: u8) -> SequenceHeader {
    let mut s = parse_sequence_header(scan_nal_units(FIXTURE)[0].data).unwrap();
    (s.width, s.height) = (w, h);
    s.tools.as_mut().unwrap().log2_max_cu_size = log2_ctu;
    s
}

fn seq(w: u32, h: u32) -> SequenceHeader {
    seq_ctu(w, h, 7)
}

fn frame(qp: u8, esao: bool, ccsao: bool) -> Avs3Frame {
    Avs3Frame {
        frame_index: 0,
        picture_type: PictureType::I,
        qp: Some(qp),
        decode_order_index: 0,
        offset: 0,
        size: 0,
        data: Vec::new(),
        esao_enable: Some(esao),
        ccsao_enable: Some(ccsao),
    }
}

#[test]
fn ctu_grid_dimensions_at_128_boundaries() {
    let mut f = frame(30, true, true);
    for (t, name) in [
        (PictureType::I, "I"),
        (PictureType::P, "P"),
        (PictureType::B, "B"),
    ] {
        f.picture_type = t;
        assert_eq!(
            (f.frame_type_str(), f.is_key_frame()),
            (name, t == PictureType::I)
        );
    }
    for (w, h, gw, gh) in [
        (1, 1, 1, 1),
        (128, 128, 1, 1),
        (129, 128, 2, 1),
        (128, 129, 1, 2),
        (352, 288, 3, 3),
        (16383, 16383, 128, 128),
    ] {
        let s = seq(w, h);
        let q = extract_qp_grid(&f, Some(&s)).unwrap();
        assert_eq!((q.grid_w, q.grid_h, q.ctu_size), (gw, gh, 128), "{w}x{h}");
        assert_eq!(q.qp.len(), (gw * gh) as usize);
        assert!(q.qp.iter().all(|&v| v == 30));
        let e = extract_esao_map(&f, Some(&s)).unwrap();
        assert_eq!(
            (e.grid_w, e.grid_h, e.esao_type.len()),
            (gw, gh, (gw * gh) as usize)
        );
        let c = extract_ccsao_map(&f, Some(&s)).unwrap();
        assert_eq!(
            (c.grid_w, c.grid_h, c.ccsao_applied.len()),
            (gw, gh, (gw * gh) as usize)
        );
    }
    // No sequence header or an empty picture: no grid.
    for s in [None, Some(seq(0, 16)), Some(seq(16, 0))] {
        assert!(extract_qp_grid(&f, s.as_ref()).is_none());
        assert!(extract_esao_map(&f, s.as_ref()).is_none());
        assert!(extract_ccsao_map(&f, s.as_ref()).is_none());
    }
    // Disabled or unknown at picture level, unknown QP, unknown CTU size.
    let s = seq(64, 64);
    assert!(extract_esao_map(&frame(30, false, true), Some(&s)).is_none());
    assert!(extract_ccsao_map(&frame(30, true, false), Some(&s)).is_none());
    assert!(extract_qp_grid(&frame(30, false, false), Some(&s)).is_some());
    let mut unknown = frame(30, true, true);
    unknown.esao_enable = None;
    unknown.ccsao_enable = None;
    assert!(extract_esao_map(&unknown, Some(&s)).is_none());
    assert!(extract_ccsao_map(&unknown, Some(&s)).is_none());
    let mut no_qp = frame(30, true, true);
    no_qp.qp = None;
    assert!(extract_qp_grid(&no_qp, Some(&s)).is_none());
    assert!(extract_esao_map(&no_qp, Some(&s)).is_none());
    assert!(extract_ccsao_map(&no_qp, Some(&s)).is_none());
    let mut no_tools = seq(64, 64);
    no_tools.tools = None;
    assert!(extract_qp_grid(&frame(30, true, true), Some(&no_tools)).is_none());
}

#[test]
fn ctu_grid_follows_the_sequence_ctu_size() {
    // log2_max_cu_width_height + 2 = 5, 6, 7: CTU 32, 64, 128. The fixture codes 64.
    let f = frame(30, true, true);
    let fixture = parse_sequence_header(scan_nal_units(FIXTURE)[0].data).unwrap();
    let q = extract_qp_grid(&f, Some(&fixture)).unwrap();
    assert_eq!((q.grid_w, q.grid_h, q.ctu_size), (6, 5, 64)); // 352x288
    for (log2, gw, gh) in [(5u8, 11, 9), (6, 6, 5), (7, 3, 3)] {
        let s = seq_ctu(352, 288, log2);
        let q = extract_qp_grid(&f, Some(&s)).unwrap();
        assert_eq!((q.grid_w, q.grid_h, q.ctu_size), (gw, gh, 1 << log2));
        assert_eq!(extract_esao_map(&f, Some(&s)).unwrap().ctu_size, 1 << log2);
        assert_eq!(extract_ccsao_map(&f, Some(&s)).unwrap().ctu_size, 1 << log2);
    }
}

#[test]
fn esao_and_ccsao_heuristics_stay_in_range() {
    // 8 x 8 CTUs, QP at both clamp ends and around the CCSAO threshold of 32.
    let s = seq(1024, 1024);
    for qp in [0u8, 3, 4, 27, 28, 31, 32, 35, 36, 63, 127] {
        let f = frame(qp, true, true);
        let e = extract_esao_map(&f, Some(&s)).unwrap();
        assert!(e.esao_type.iter().all(|&t| t <= 5));
        assert!(e
            .esao_class
            .iter()
            .zip(&e.esao_type)
            .all(|(&c, &t)| c == t.min(4)));
        assert_eq!(e.esao_type[0], qp % 6);
        let c = extract_ccsao_map(&f, Some(&s)).unwrap();
        assert!(c.luma_code.iter().all(|&v| v < 5));
        for (i, &v) in c.luma_code.iter().enumerate() {
            assert_eq!(
                usize::from(v),
                (usize::from(qp) + 3 * i) % 5,
                "qp {qp} ctu {i}"
            );
        }
        // local QP = clamp(qp + i % 8 - 4, 0, 63) < 32.
        for (i, &applied) in c.ccsao_applied.iter().enumerate() {
            let local = (i32::from(qp) + (i as i32 % 8) - 4).clamp(0, 63);
            assert_eq!(applied, local < 32, "qp {qp} ctu {i}");
        }
    }
    // QP 0..=3: every CTU applied; QP >= 36: none.
    let all = |qp| {
        extract_ccsao_map(&frame(qp, true, true), Some(&s))
            .unwrap()
            .ccsao_applied
    };
    assert!(all(3).iter().all(|&a| a));
    assert!(all(36).iter().all(|&a| !a));
    assert!(all(30).iter().any(|&a| a) && all(30).iter().any(|&a| !a));
}

// ── syntax entries ───────────────────────────────────────────────────────────

#[test]
fn syntax_entries_follow_the_parsed_values() {
    // Offsets count from the unit's start code: the header's first bit is 4 bytes in.
    let s = parse_sequence_header(scan_nal_units(FIXTURE)[0].data).unwrap();
    let e = sequence_header_syntax(&s, 100);
    let kv: Vec<(&str, &str, usize)> = e
        .iter()
        .map(|x| (x.key.as_str(), x.value.as_str(), x.byte_offset))
        .collect();
    let t = s.tools.as_ref().unwrap();
    let f = 104 + t.filter_flags_bit / 8;
    assert_eq!(
        kv,
        [
            ("profile_id", "Main10", 104),
            ("level_id", "32", 105),
            ("progressive_sequence", "1", 106),
            ("field_coded_sequence", "0", 106),
            ("horizontal_size", "352", 106), // bit 21
            ("vertical_size", "288", 108),   // bit 36
            ("chroma_format", "Yuv420", 110),
            ("sample_precision", "2 (10-bit)", 110),
            ("encoding_precision", "2", 110),
            ("aspect_ratio", "1", 111),    // bit 59
            ("frame_rate_code", "3", 111), // bit 63
            ("bit_rate", "5000", 112),     // bit 68
            ("low_delay", "1", 116),       // bit 99
            ("temporal_id_enable_flag", "0", 116),
            ("bbv_buffer_size", "1000", 116), // bit 102
            ("max_dpb_minus1", "3", 119),     // bit 121
            ("secondary_transform_enable_flag", "0", f),
            (
                "sample_adaptive_offset_enable_flag",
                "1",
                104 + (t.filter_flags_bit + 1) / 8
            ),
            (
                "adaptive_leveling_filter_enable_flag (ALF)",
                "1",
                104 + (t.filter_flags_bit + 2) / 8
            ),
        ]
    );
    // Main (no encoding_precision) shifts what follows by 3 bits; no tools, no tool entries.
    let mut m = s.clone();
    m.profile = Avs3Profile::Main8;
    m.tools = None;
    let e = sequence_header_syntax(&m, 0);
    assert!(e.iter().all(|x| x.key != "encoding_precision"));
    assert_eq!(e.len(), 15);
    let mdpb = e.iter().find(|x| x.key == "max_dpb_minus1").unwrap();
    assert_eq!(mdpb.byte_offset, 4 + (55 + 63) / 8);

    let r = extract_avs3_frames(FIXTURE, 0).unwrap();
    let seq = r.sequence_header.as_ref();
    for f in &r.frames {
        let p = picture_header_syntax(f, seq);
        let kv: Vec<(&str, String, usize)> = p
            .iter()
            .map(|x| (x.key.as_str(), x.value.clone(), x.byte_offset))
            .collect();
        let o = f.offset;
        let first = if f.is_key_frame() {
            ("picture_type", "I".to_string(), o + 3)
        } else {
            (
                "picture_coding_type",
                format!("{:?}", f.picture_type),
                o + 8,
            )
        };
        assert_eq!(kv[0], first);
        assert_eq!(kv[1].0, "bbv_delay");
        assert_eq!(
            kv[2],
            (
                "decode_order_index",
                f.decode_order_index.to_string(),
                o + 8
            )
        );
        assert_eq!(kv[3].0, "picture_qp");
        assert_eq!(kv[3].1, f.qp.unwrap().to_string());
        assert_eq!(kv.len(), 4);
        // Without the sequence header only the type is known.
        assert_eq!(picture_header_syntax(f, None).len(), 1);
    }
    let i = &r.frames[0];
    assert_eq!(
        picture_header_syntax(i, seq)[1].value,
        0x1234_5678.to_string()
    );
}

#[test]
fn error_messages() {
    assert_eq!(
        Avs3Error::TooShort { need: 5, have: 2 }.to_string(),
        "Stream too short (need 5 bytes, have 2)"
    );
    assert_eq!(
        Avs3Error::InvalidStartCode { offset: 16 }.to_string(),
        "Invalid start code at offset 0x10"
    );
    assert_eq!(
        Avs3Error::UnexpectedEof.to_string(),
        "Unexpected end of NAL unit"
    );
}

proptest! {
    #[test]
    fn arbitrary_bytes_never_panic(data in proptest::collection::vec(any::<u8>(), 0..256)) {
        let _ = parse_sequence_header(&data);
        let fixture_seq = parse_sequence_header(scan_nal_units(FIXTURE)[0].data).unwrap();
        let _ = parse_i_picture_header(&data, &fixture_seq);
        let _ = parse_pb_picture_header(&data, &fixture_seq);
        let r = extract_avs3_frames(&data, 0).unwrap();
        for f in &r.frames {
            prop_assert!(f.offset + f.size <= data.len());
            let _ = extract_qp_grid(f, r.sequence_header.as_ref());
            let _ = extract_esao_map(f, r.sequence_header.as_ref());
            let _ = extract_ccsao_map(f, r.sequence_header.as_ref());
            let _ = picture_header_syntax(f, r.sequence_header.as_ref());
            let _ = picture_header_syntax(f, None);
        }
        if let Some(s) = &r.sequence_header {
            prop_assert!(s.width < 1 << 14 && s.height < 1 << 14);
            let _ = sequence_header_syntax(s, 0);
        }
    }

    #[test]
    fn arbitrary_units_never_panic(
        units in proptest::collection::vec(
            (prop_oneof![Just(0xB0u8), Just(0xB3), Just(0xB6), Just(0xB1), Just(0x00), Just(0xB5)],
             proptest::collection::vec(any::<u8>(), 0..40)),
            0..10),
        limit in 0usize..4,
    ) {
        let mut d = Vec::new();
        for (sci, p) in &units {
            d.extend([0, 0, 1, *sci]);
            d.extend(p);
        }
        let r = extract_avs3_frames(&d, limit).unwrap();
        if limit > 0 {
            prop_assert!(r.frames.len() <= limit);
        }
        for (i, f) in r.frames.iter().enumerate() {
            prop_assert_eq!(f.frame_index, i);
            prop_assert_eq!(&d[f.offset..f.offset + 3], &[0, 0, 1]);
        }
    }

    #[test]
    fn ue_round_trips(v in 0u32..u32::MAX) {
        let v1 = u64::from(v) + 1;
        let n = 64 - v1.leading_zeros();
        let bits = 2 * n - 1;
        let code = (v1 as u128) << (128 - bits);
        let d = code.to_be_bytes();
        prop_assert_eq!(BitReader::new(&d).read_ue().unwrap(), v);
    }
}
