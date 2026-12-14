//! Public API branches that no clip and no other test reaches (U18 #792, #911): RBSP trailing
//! bits, the NAL unit type table, error conversion, stream-level accessors, frame grouping
//! without slice headers, the frame UnitNode, overlay grid sizes and the syntax tree's optional
//! fields. Bugs found here are pinned by `#[ignore]` tests named after their issue.

use bitvue_engine::{codec::Codec, BitvueError, BlockMode, CodecError};
use bitvue_hevc::frames::{HevcFrame, HevcFrameType};
use bitvue_hevc::syntax::{build_syntax_tree, SyntaxNode};
use bitvue_hevc::vps::TimingInfo;
use bitvue_hevc::*;
use proptest::prelude::*;
use std::collections::HashMap;

fn clip(name: &str) -> Vec<u8> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
    std::fs::read(root.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// Start code, 2-byte NAL unit header (layer 0, TemporalId 0) and the payload as given.
fn nal(nal_type: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = vec![0, 0, 0, 1, nal_type << 1, 1];
    out.extend_from_slice(payload);
    out
}

// ---------------------------------------------------------------------------
// rbsp_trailing_bits() (7.3.2.11)
// ---------------------------------------------------------------------------

#[test]
fn rbsp_trailing_bits_are_a_one_then_zeros_to_the_byte_boundary() {
    let check = |data: &[u8], skip: u8| {
        let mut r = BitReader::new(data);
        if skip > 0 {
            r.read_bits(skip).unwrap();
        }
        r.read_rbsp_trailing_bits().map(|()| r.position())
    };
    assert_eq!(check(&[0x80], 0).unwrap(), 8);
    assert_eq!(check(&[0b1011_0000], 3).unwrap(), 8);
    assert_eq!(check(&[0x01], 7).unwrap(), 8);
    assert_eq!(check(&[0xFF, 0x80], 8).unwrap(), 16);
    let msg = |r: std::result::Result<u64, HevcError>| match r {
        Err(HevcError::InvalidData(m)) => m,
        other => panic!("{other:?}"),
    };
    assert!(msg(check(&[0x00], 0)).contains("rbsp_stop_one_bit"));
    assert!(msg(check(&[0b1100_0000], 0)).contains("rbsp_alignment_zero_bit"));
    assert!(msg(check(&[0b1000_0001], 0)).contains("rbsp_alignment_zero_bit"));
    assert!(matches!(check(&[], 0), Err(HevcError::UnexpectedEof(0))));
    assert!(matches!(
        check(&[0xFF], 8),
        Err(HevcError::UnexpectedEof(8))
    ));
}

proptest! {
    /// The stop bit after any number of payload bits, then zeros: accepted, and the reader ends
    /// on the byte boundary. Any one of the zeros set to 1: rejected.
    #[test]
    fn trailing_bits_after_any_payload(payload in prop::collection::vec(any::<bool>(), 0..40), flip in any::<prop::sample::Index>()) {
        let mut bits = payload.clone();
        bits.push(true);
        let zeros = (8 - bits.len() % 8) % 8;
        bits.extend(std::iter::repeat_n(false, zeros));
        let bytes: Vec<u8> = bits.chunks(8).map(|c| c.iter().fold(0u8, |a, &b| (a << 1) | u8::from(b))).collect();
        let mut r = BitReader::new(&bytes);
        for _ in 0..payload.len() {
            r.read_bit().unwrap();
        }
        prop_assert!(r.read_rbsp_trailing_bits().is_ok());
        prop_assert!(r.is_byte_aligned());
        prop_assert!(!r.more_rbsp_data());
        if zeros > 0 {
            let at = payload.len() + 1 + flip.index(zeros);
            let mut bad = bytes.clone();
            bad[at / 8] |= 0x80 >> (at % 8);
            let mut r = BitReader::new(&bad);
            for _ in 0..payload.len() {
                r.read_bit().unwrap();
            }
            prop_assert!(r.more_rbsp_data());
            prop_assert!(r.read_rbsp_trailing_bits().is_err());
        }
    }
}

// ---------------------------------------------------------------------------
// nal_unit_type (Table 7-1)
// ---------------------------------------------------------------------------

/// Table 7-1: name, VCL, IRAP and the sub-layer reference picture rule (7.4.2.2: types 0..=14
/// even are sub-layer non-reference) for every value of the 6 bits.
#[test]
fn nal_unit_types_follow_table_7_1() {
    let named = [
        (0, "TRAIL_N"),
        (1, "TRAIL_R"),
        (2, "TSA_N"),
        (3, "TSA_R"),
        (4, "STSA_N"),
        (5, "STSA_R"),
        (6, "RADL_N"),
        (7, "RADL_R"),
        (8, "RASL_N"),
        (9, "RASL_R"),
        (16, "BLA_W_LP"),
        (17, "BLA_W_RADL"),
        (18, "BLA_N_LP"),
        (19, "IDR_W_RADL"),
        (20, "IDR_N_LP"),
        (21, "CRA_NUT"),
        (32, "VPS_NUT"),
        (33, "SPS_NUT"),
        (34, "PPS_NUT"),
        (35, "AUD_NUT"),
        (36, "EOS_NUT"),
        (37, "EOB_NUT"),
        (38, "FD_NUT"),
        (39, "PREFIX_SEI_NUT"),
        (40, "SUFFIX_SEI_NUT"),
    ];
    let names: HashMap<u8, &str> = named.into_iter().collect();
    for v in 0u8..64 {
        let t = NalUnitType::from_u8(v);
        assert_eq!(
            t.name(),
            *names.get(&v).unwrap_or(&"RESERVED/UNSPEC"),
            "{v}"
        );
        assert_eq!(t.is_vcl(), v <= 31, "{v}");
        assert_eq!(t.is_irap(), (16..=21).contains(&v), "{v}");
        assert_eq!(t.is_idr(), v == 19 || v == 20, "{v}");
        assert_eq!(t.is_bla(), (16..=18).contains(&v), "{v}");
        assert_eq!(t.is_cra(), v == 21, "{v}");
        assert_eq!(t.is_radl(), v == 6 || v == 7, "{v}");
        assert_eq!(t.is_rasl(), v == 8 || v == 9, "{v}");
        assert_eq!(t.is_leading(), (6..=9).contains(&v), "{v}");
        assert_eq!(t.is_trailing(), v <= 1, "{v}");
        if v <= 15 {
            assert_eq!(t.is_reference(), v % 2 == 1, "{v}");
        } else if v <= 21 {
            assert!(t.is_reference(), "{v}");
        }
        // The values with a name or an explicit reserved arm map to themselves.
        if v <= 23 || (32..=40).contains(&v) {
            assert_eq!(t as u8, v);
        }
    }
}

/// The reserved and unspecified types map to the last value of their range today (#1108 keeps
/// the value).
#[test]
fn reserved_nal_unit_types_collapse_to_the_last_of_their_range_as_read_today() {
    for (range, last) in [(24u8..=31, 31u8), (41..=47, 47), (48..=63, 63)] {
        for v in range {
            assert_eq!(NalUnitType::from_u8(v) as u8, last, "{v}");
        }
    }
}

#[test]
#[ignore = "#1108: from_u8 collapses reserved nal_unit_type values 24..=30, 41..=46, 48..=62"]
fn reserved_nal_unit_types_keep_their_value_1108() {
    for v in 0u8..64 {
        assert_eq!(NalUnitType::from_u8(v) as u8, v, "{v}");
    }
}

#[test]
fn nal_unit_accessors_read_the_header() {
    let data = clip("hevc_x265_cra_rasl_64x32.hevc");
    for n in parse_nal_units(&data).unwrap() {
        let t = n.header.nal_unit_type;
        assert_eq!(n.nal_type(), t);
        assert_eq!(n.is_vcl(), t.is_vcl());
        assert_eq!(n.is_idr(), t.is_idr());
        assert_eq!(n.is_cra(), t.is_cra());
        assert_eq!(n.is_bla(), t.is_bla());
        assert_eq!(n.is_irap(), t.is_irap());
        assert_eq!(n.rbsp(), n.payload.as_slice());
    }
    // IRAP types the clips do not have: BLA_W_LP, BLA_W_RADL, BLA_N_LP, IDR_N_LP
    let data: Vec<u8> = (16u8..=21).flat_map(|t| nal(t, &[0x80])).collect();
    let units = parse_nal_units(&data).unwrap();
    let got: Vec<(bool, bool, bool, bool)> = units
        .iter()
        .map(|n| (n.is_bla(), n.is_idr(), n.is_cra(), n.is_irap()))
        .collect();
    let (t, f) = (true, false);
    assert_eq!(
        got,
        [
            (t, f, f, t),
            (t, f, f, t),
            (t, f, f, t),
            (f, t, f, t),
            (f, t, f, t),
            (f, f, t, t)
        ]
    );
}

/// Pps::has_tiles needs both the flag and the parsed tile layout.
#[test]
fn has_tiles_needs_the_flag_and_the_layout() {
    for (flag, config, want) in [
        (true, true, true),
        (true, false, false),
        (false, true, false),
        (false, false, false),
    ] {
        let pps = Pps {
            tiles_enabled_flag: flag,
            tile_config: config.then(bitvue_hevc::pps::TileConfig::default),
            ..Pps::default()
        };
        assert_eq!(pps.has_tiles(), want, "{flag} {config}");
    }
}

/// A NAL unit shorter than its 2-byte header is skipped, the next one is read.
#[test]
fn a_one_byte_nal_unit_is_skipped() {
    let mut data = vec![0, 0, 1, 0x40];
    data.extend(nal(35, &[0x50]));
    let units = parse_nal_units(&data).unwrap();
    assert_eq!(units.len(), 1);
    assert_eq!(units[0].header.nal_unit_type, NalUnitType::AudNut);
    assert_eq!(units[0].offset, 8);
}

/// A clip with one extra NAL unit whose forbidden_zero_bit is 1.
fn clip_with_forbidden_bit() -> (Vec<u8>, Vec<u8>) {
    let good = clip("hevc_x265_radl_64x32.hevc");
    let mut bad = good.clone();
    bad.extend([0, 0, 0, 1, 0x80 | (39 << 1), 1, 0x05, 0x80]);
    (good, bad)
}

/// Today one NAL unit header with forbidden_zero_bit 1 fails the whole stream, and frame
/// extraction reports it as a parse error at offset 0 (#1109 changes this).
#[test]
fn a_forbidden_zero_bit_fails_the_whole_stream_as_read_today() {
    let (_, bad) = clip_with_forbidden_bit();
    assert!(
        matches!(parse_nal_units(&bad), Err(HevcError::InvalidData(m)) if m.contains("forbidden_zero_bit"))
    );
    assert!(parse_hevc(&bad).is_err());
    match extract_annex_b_frames(&bad) {
        Err(BitvueError::Parse { offset, message }) => {
            assert_eq!(offset, 0);
            assert!(message.contains("forbidden_zero_bit"), "{message}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
#[ignore = "#1109: one NAL unit with forbidden_zero_bit 1 makes parse_nal_units fail the whole stream"]
fn a_forbidden_zero_bit_drops_only_its_nal_unit_1109() {
    let (good, bad) = clip_with_forbidden_bit();
    let want = parse_hevc(&good).unwrap();
    let got = parse_hevc(&bad).expect("the other NAL units still parse");
    assert_eq!(got.slices.len(), want.slices.len());
    assert_eq!(
        extract_annex_b_frames(&bad).unwrap().len(),
        extract_annex_b_frames(&good).unwrap().len()
    );
}

// ---------------------------------------------------------------------------
// HevcError from the shared CodecError
// ---------------------------------------------------------------------------

#[test]
fn codec_errors_convert_variant_by_variant() {
    let c = Codec::Hevc;
    let conv = |e: CodecError| HevcError::from(e).to_string();
    assert!(matches!(
        HevcError::from(CodecError::UnexpectedEof {
            codec: c,
            position: 77
        }),
        HevcError::UnexpectedEof(77)
    ));
    assert!(matches!(
        HevcError::from(CodecError::InsufficientData {
            codec: c,
            expected: 9,
            actual: 4
        }),
        HevcError::InsufficientData {
            expected: 9,
            actual: 4
        }
    ));
    assert!(matches!(
        HevcError::from(CodecError::Parse { codec: c, offset: 12, message: "m".into() }),
        HevcError::Parse { offset: 12, message } if message == "m"
    ));
    let io = std::io::Error::other("disk");
    assert!(
        matches!(HevcError::from(CodecError::Io { codec: c, source: io }), HevcError::Io(e) if e.to_string() == "disk")
    );
    for (e, want) in [
        (
            CodecError::InvalidData {
                codec: c,
                message: "bad".into(),
            },
            "Invalid data: bad",
        ),
        (
            CodecError::Unsupported {
                codec: c,
                feature: "tiles".into(),
            },
            "Invalid data: Unsupported: tiles",
        ),
        (
            CodecError::MissingParameter {
                codec: c,
                parameter: "SPS 3".into(),
            },
            "Invalid data: Missing parameter: SPS 3",
        ),
        (
            CodecError::CodecSpecific {
                codec: c,
                message: "x".into(),
            },
            "Invalid data: x",
        ),
    ] {
        assert_eq!(conv(e), want);
    }
}

// ---------------------------------------------------------------------------
// HevcStream accessors and parse_hevc_quick
// ---------------------------------------------------------------------------

/// frame_rate: the VPS timing when both of its values are non-zero, else the SPS VUI timing
/// when present and non-zero, else none.
#[test]
fn frame_rate_falls_back_from_the_vps_to_the_vui() {
    let base = parse_hevc(&clip("hevc_x265_hrd_vui_64x64.hevc")).unwrap();
    let timing = |units: u32, scale: u32| TimingInfo {
        num_units_in_tick: units,
        time_scale: scale,
        ..TimingInfo::default()
    };
    let with = |vps: Option<TimingInfo>, vui: Option<(bool, Option<u32>, Option<u32>)>| {
        let mut s = base.clone();
        for v in s.vps_map.values_mut() {
            v.timing_info = vps.clone();
        }
        for sps in s.sps_map.values_mut() {
            sps.vui_parameters = vui.map(|(present, units, scale)| VuiParameters {
                timing_info_present_flag: present,
                num_units_in_tick: units,
                time_scale: scale,
                ..VuiParameters::default()
            });
        }
        s.frame_rate()
    };
    let vui = Some((true, Some(1), Some(50)));
    assert_eq!(with(Some(timing(1001, 60000)), vui), Some(60000.0 / 1001.0));
    assert_eq!(with(Some(timing(0, 60000)), vui), Some(50.0));
    assert_eq!(with(Some(timing(1001, 0)), vui), Some(50.0));
    assert_eq!(with(None, vui), Some(50.0));
    assert_eq!(with(None, None), None);
    assert_eq!(with(None, Some((false, Some(1), Some(50)))), None);
    assert_eq!(with(None, Some((true, None, Some(50)))), None);
    assert_eq!(with(None, Some((true, Some(1), None))), None);
    assert_eq!(with(None, Some((true, Some(0), Some(50)))), None);
    assert_eq!(with(None, Some((true, Some(1), Some(0)))), None);
}

/// Metamorphic: parse_hevc_quick of two concatenated streams counts both, and the size,
/// profile and level are those of the first SPS.
#[test]
fn quick_info_of_two_streams_adds_counts_and_keeps_the_first_sps() {
    let a = clip("hevc_x265_cra_poc100_64x32.hevc");
    let b = clip("hevc_x265_hrd_vui_64x64.hevc");
    let (qa, qb) = (parse_hevc_quick(&a).unwrap(), parse_hevc_quick(&b).unwrap());
    for (first, second, both) in [
        (&qa, &qb, [&a[..], &b[..]].concat()),
        (&qb, &qa, [&b[..], &a[..]].concat()),
    ] {
        let q = parse_hevc_quick(&both).unwrap();
        assert_eq!(q.nal_count, first.nal_count + second.nal_count);
        assert_eq!(q.vps_count, first.vps_count + second.vps_count);
        assert_eq!(q.sps_count, first.sps_count + second.sps_count);
        assert_eq!(q.pps_count, first.pps_count + second.pps_count);
        assert_eq!(q.idr_count, first.idr_count + second.idr_count);
        assert_eq!(q.frame_count, first.frame_count + second.frame_count);
        assert_eq!(
            (q.width, q.height, q.profile, q.level),
            (first.width, first.height, first.profile, first.level)
        );
    }
    assert_ne!((qa.width, qa.height), (qb.width, qb.height));
}

#[test]
fn parameter_set_getters_find_each_id() {
    let s = parse_hevc(&clip("hevc_x265_radl_64x32.hevc")).unwrap();
    for id in 0..=63u8 {
        assert_eq!(
            s.get_vps(id).is_some(),
            s.vps_map.contains_key(&id),
            "vps {id}"
        );
        assert_eq!(
            s.get_sps(id).is_some(),
            s.sps_map.contains_key(&id),
            "sps {id}"
        );
        assert_eq!(
            s.get_pps(id).is_some(),
            s.pps_map.contains_key(&id),
            "pps {id}"
        );
    }
    assert_eq!(s.get_vps(0).unwrap().vps_video_parameter_set_id, 0);
    assert_eq!(s.get_pps(0).unwrap().pps_pic_parameter_set_id, 0);
}

/// Metamorphic: AUD, filler and SEI NAL units in front of every slice segment change neither
/// the slices nor their POCs (only VCL NAL units are slice segments, and the others do not reset
/// the picture being collected).
#[test]
fn non_vcl_nal_units_between_slices_change_nothing() {
    for name in [
        "hevc_x265_slices_64x64.hevc",
        "hevc_x265_cra_rasl_64x32.hevc",
        "hevc_x265_radl_64x32.hevc",
    ] {
        let data = clip(name);
        let plain = parse_hevc(&data).unwrap();
        let mut padded = Vec::new();
        for unit in &plain.nal_units {
            if unit.is_vcl() {
                padded.extend(nal(35, &[0x50]));
                padded.extend(nal(38, &[0xFF, 0xFF, 0x80]));
                padded.extend(nal(39, &[0x05, 0x01, 0x00, 0x80]));
            }
            padded.extend([0, 0, 0, 1]);
            let start = unit.offset as usize;
            padded.extend_from_slice(&data[start..start + unit.size as usize]);
        }
        let s = parse_hevc(&padded).unwrap();
        let key = |s: &HevcStream| -> Vec<String> {
            s.slices
                .iter()
                .map(|p| {
                    format!(
                        "{:?} {} {} {:?}",
                        p.header.slice_type,
                        p.poc,
                        p.no_rasl_output_flag,
                        p.header.slice_segment_address
                    )
                })
                .collect()
        };
        assert_eq!(key(&s), key(&plain), "{name}");
    }
}

#[test]
fn idr_and_irap_frames_are_the_slices_of_those_nal_unit_types() {
    for name in [
        "hevc_x265_cra_rasl_64x32.hevc",
        "hevc_x265_radl_64x32.hevc",
        "hevc_test.hevc",
    ] {
        let s = parse_hevc(&clip(name)).unwrap();
        let pick = |f: fn(&NalUnitType) -> bool| -> Vec<usize> {
            s.slices
                .iter()
                .filter(|p| f(&s.nal_units[p.nal_index].header.nal_unit_type))
                .map(|p| p.nal_index)
                .collect()
        };
        let idr: Vec<usize> = s.idr_frames().iter().map(|p| p.nal_index).collect();
        let irap: Vec<usize> = s.irap_frames().iter().map(|p| p.nal_index).collect();
        assert_eq!(idr, pick(NalUnitType::is_idr), "{name}");
        assert_eq!(irap, pick(NalUnitType::is_irap), "{name}");
        assert!(idr.iter().all(|i| irap.contains(i)), "{name}");
    }
    let cra = parse_hevc(&clip("hevc_x265_cra_rasl_64x32.hevc")).unwrap();
    assert!(cra.irap_frames().len() > cra.idr_frames().len());
}

/// A P / B header built by hand with no RPS picture has empty lists (NumPicTotalCurr 0 is not
/// allowed, 7.4.7.2); with pps_curr_pic_ref_enabled_flag the current picture fills them.
#[test]
fn reference_lists_without_rps_pictures() {
    let sps = clip_sps("hevc_x265_radl_64x32.hevc");
    let pps = Pps::default();
    for slice_type in [SliceType::P, SliceType::B] {
        let h = SliceHeader {
            slice_type,
            num_ref_idx_l0_active_minus1: 1,
            num_ref_idx_l1_active_minus1: 2,
            ..SliceHeader::default()
        };
        assert_eq!(
            h.ref_pic_lists(&sps, &pps),
            (vec![], vec![]),
            "{slice_type:?}"
        );
        let scc = Pps {
            scc: Some(bitvue_hevc::pps::PpsSccExtension {
                pps_curr_pic_ref_enabled_flag: true,
                ..Default::default()
            }),
            ..Pps::default()
        };
        let h = SliceHeader {
            num_pic_total_curr: 1,
            ..h
        };
        let (l0, l1) = h.ref_pic_lists(&sps, &scc);
        assert_eq!(l0, vec![RefPicListEntry::CurrPic; 2]);
        let want_l1 = if slice_type == SliceType::B { 3 } else { 0 };
        assert_eq!(l1, vec![RefPicListEntry::CurrPic; want_l1]);
    }
}

// ---------------------------------------------------------------------------
// Frame grouping and the frame UnitNode
// ---------------------------------------------------------------------------

/// Without a PPS no slice header parses. A segment with first_slice_segment_in_pic_flag 0 then
/// joins the frame before it (no header to compare PPS ids with); an AUD ends the frame, other
/// non-VCL NAL units do not.
#[test]
fn frames_without_slice_headers_group_by_the_first_slice_flag_and_aud() {
    let trail = |first: bool| nal(1, &[if first { 0x80 } else { 0x40 }, 0x11]);
    let sei = nal(39, &[0x05, 0x80]);
    let aud = nal(35, &[0x50]);
    let frames = |parts: &[&Vec<u8>]| {
        let data: Vec<u8> = parts.iter().flat_map(|p| p.iter().copied()).collect();
        extract_annex_b_frames(&data).unwrap()
    };
    let (t1, t0) = (trail(true), trail(false));

    let f = frames(&[&t1, &t0]);
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].size, 8);
    assert!(f[0].slice_header.is_none());
    assert_eq!(f[0].frame_type, HevcFrameType::Unknown);
    assert_eq!((f[0].poc, f[0].frame_num), (0, 0));
    assert!(f[0].is_ref && !f[0].is_idr && !f[0].is_irap);
    assert_eq!(f[0].temporal_id, Some(0));

    assert_eq!(frames(&[&t1, &sei, &t0]).len(), 1);
    assert_eq!(frames(&[&t1, &aud, &t0]).len(), 2);
    assert_eq!(frames(&[&t1, &t1]).len(), 2);
    assert_eq!(frames(&[&aud, &t0, &t0, &aud]).len(), 1);
    let f = frames(&[&t0, &aud, &t0]);
    assert_eq!(f.iter().map(|f| f.frame_index).collect::<Vec<_>>(), [0, 1]);
    assert_eq!(f[1].offset, t0.len() + aud.len() + 4);
}

/// The radl clip and one more TRAIL_R picture whose slice header names a PPS (id 5) the stream
/// does not have.
fn clip_with_headerless_last_frame() -> Vec<HevcFrame> {
    let mut data = clip("hevc_x265_radl_64x32.hevc");
    // first_slice_segment_in_pic_flag 1, slice_pic_parameter_set_id ue(5)
    data.extend(nal(1, &[0x98, 0x11]));
    extract_annex_b_frames(&data).unwrap()
}

/// Today a frame without a parsed slice header keeps the POC, frame_num, type and slice header
/// of the frame before it (#1112 resets them).
#[test]
fn a_frame_without_a_slice_header_keeps_the_previous_frame_fields_as_read_today() {
    let f = clip_with_headerless_last_frame();
    let (a, b) = (&f[f.len() - 2], &f[f.len() - 1]);
    assert_eq!(
        (b.poc, b.frame_num, b.frame_type),
        (a.poc, a.frame_num, a.frame_type)
    );
    assert_eq!(
        format!("{:?}", b.slice_header),
        format!("{:?}", a.slice_header)
    );
    assert!(b.slice_header.is_some());
}

#[test]
#[ignore = "#1112: PendingFrame keeps poc, frame_num, frame_type and slice_header from the previous frame"]
fn a_frame_without_a_slice_header_has_no_header_fields_1112() {
    let f = clip_with_headerless_last_frame();
    let last = f.last().unwrap();
    assert!(last.slice_header.is_none());
    assert_eq!(last.frame_type, HevcFrameType::Unknown);
    assert_eq!((last.poc, last.frame_num), (0, 0));
}

#[test]
fn frame_builder_sets_every_field() {
    let header = SliceHeader {
        slice_type: SliceType::B,
        ..SliceHeader::default()
    };
    let f = HevcFrame::builder()
        .frame_index(3)
        .frame_type(HevcFrameType::B)
        .offset(10)
        .size(20)
        .poc(-2)
        .frame_num(7)
        .is_idr(false)
        .is_irap(false)
        .is_ref(true)
        .temporal_id(2)
        .slice_header(header)
        .width(48)
        .height(24)
        .build();
    assert_eq!(
        (f.width, f.height, f.temporal_id, f.poc),
        (48, 24, Some(2), -2)
    );
    assert_eq!(f.slice_header.unwrap().slice_type, SliceType::B);
    assert!(f.nal_data.is_empty());
    let g = HevcFrame::builder()
        .frame_index(0)
        .frame_type(HevcFrameType::I)
        .offset(0)
        .size(0)
        .poc(0)
        .frame_num(0)
        .is_idr(true)
        .is_irap(true)
        .is_ref(true)
        .build();
    assert_eq!((g.width, g.height, g.temporal_id), (0, 0, None));
    assert!(g.slice_header.is_none());
}

fn frame(slice_type: SliceType, width: u32, height: u32, l0: u8, l1: u8) -> HevcFrame {
    HevcFrame::builder()
        .frame_index(1)
        .frame_type(HevcFrameType::from_slice_type(slice_type.as_str()))
        .offset(100)
        .size(9)
        .poc(4)
        .frame_num(4)
        .is_idr(false)
        .is_irap(false)
        .is_ref(true)
        .slice_header(SliceHeader {
            slice_type,
            num_ref_idx_l0_active_minus1: l0,
            num_ref_idx_l1_active_minus1: l1,
            slice_pic_order_cnt_lsb: 4,
            ..SliceHeader::default()
        })
        .width(width)
        .height(height)
        .build()
}

/// The MV grid of a P / B frame uses the frame size, or 1920x1080 when the frame has none;
/// I frames have neither an MV grid nor reference slots; P frames have l0 slots, B frames
/// l0 + l1.
#[test]
fn unit_node_grid_size_and_reference_slots() {
    let n = hevc_frame_to_unit_node(&frame(SliceType::P, 0, 0, 2, 5), 0);
    let g = n.mv_grid.unwrap();
    assert_eq!(
        (g.coded_width, g.coded_height, g.grid_w, g.grid_h),
        (1920, 1080, 120, 68)
    );
    assert_eq!(n.ref_frames, Some(vec![0, 1, 2]));
    let n = hevc_frame_to_unit_node(&frame(SliceType::B, 64, 0, 0, 1), 0);
    assert_eq!(n.mv_grid.unwrap().coded_height, 1080);
    assert_eq!(n.ref_frames, Some(vec![0, 1, 2]));
    let n = hevc_frame_to_unit_node(&frame(SliceType::B, 0, 48, 1, 1), 0);
    assert_eq!(n.mv_grid.unwrap().coded_width, 1920);
    let n = hevc_frame_to_unit_node(&frame(SliceType::P, 1, 1, 0, 0), 0);
    let g = n.mv_grid.unwrap();
    assert_eq!(
        (g.coded_width, g.coded_height, g.grid_w, g.grid_h),
        (1, 1, 1, 1)
    );
    let n = hevc_frame_to_unit_node(&frame(SliceType::P, 64, 48, 0, 0), 0);
    let g = n.mv_grid.unwrap();
    assert_eq!((g.coded_width, g.coded_height), (64, 48));
    assert_eq!(n.ref_frames, Some(vec![0]));
    let n = hevc_frame_to_unit_node(&frame(SliceType::I, 64, 48, 3, 3), 0);
    assert!(n.mv_grid.is_none() && n.ref_frames.is_none());
    assert_eq!(&*n.display_name, "Frame 1 (I)");
    assert_eq!(
        (n.offset, n.size, n.frame_index, n.pts),
        (100, 9, Some(1), Some(4))
    );
}

/// Frames of a clip, with the parameter-set NAL units of the stream.
fn frames_and_params(name: &str) -> (HevcStream, Vec<HevcFrame>) {
    let data = clip(name);
    (
        parse_hevc(&data).unwrap(),
        extract_annex_b_frames(&data).unwrap(),
    )
}

#[test]
#[ignore = "#1110: hevc_frame_to_unit_node passes 26 as pic_init_qp_minus26, so qp_avg is SliceQpY + 26 capped at 51"]
fn unit_node_qp_is_slice_qp_1110() {
    let (stream, frames) = frames_and_params("hevc_x265_cra_poc100_64x32.hevc");
    for f in &frames {
        let h = f.slice_header.as_ref().unwrap();
        let pps = &stream.pps_map[&h.slice_pic_parameter_set_id];
        let n = hevc_frame_to_unit_node(f, 0);
        assert_eq!(
            n.qp_avg,
            Some(i32::from(h.qp(pps)) as u8),
            "frame {}",
            f.frame_index
        );
    }
}

#[test]
#[ignore = "#1110: hevc_frame_to_unit_node takes pts from slice_pic_order_cnt_lsb, not the POC"]
fn unit_node_pts_is_the_poc_1110() {
    let (_, frames) = frames_and_params("hevc_x265_cra_poc100_64x32.hevc");
    assert!(frames.iter().any(|f| f.poc != f.frame_num as i32));
    for f in &frames {
        assert_eq!(
            hevc_frame_to_unit_node(f, 0).pts,
            Some(f.poc as u64),
            "frame {}",
            f.frame_index
        );
    }
}

#[test]
#[ignore = "#1110: the frame's NAL data has no start codes and no parameter sets, so the MV grid never sees its slices"]
fn unit_node_mv_grid_reads_the_frame_slices_1110() {
    let (_, frames) = frames_and_params("hevc_x265_skip_wpp_sao_64x64.hevc");
    let p = frames
        .iter()
        .find(|f| f.frame_type == HevcFrameType::P)
        .unwrap();
    let n = hevc_frame_to_unit_node(p, 0);
    let modes = n.mv_grid.unwrap().mode.unwrap();
    assert!(modes.iter().all(|m| *m == BlockMode::Skip), "{modes:?}");
}

// ---------------------------------------------------------------------------
// Overlay grids
// ---------------------------------------------------------------------------

fn clip_sps(name: &str) -> Sps {
    parse_hevc(&clip(name)).unwrap().sps_map[&0].clone()
}

/// grid_w * grid_h past u32 is refused, not wrapped.
#[test]
fn grid_sizes_past_u32_are_an_error() {
    let mut sps = clip_sps("hevc_x265_radl_64x32.hevc");
    sps.pic_width_in_luma_samples = u32::MAX;
    sps.pic_height_in_luma_samples = u32::MAX;
    let too_large = |e: BitvueError| matches!(e, BitvueError::Decode(m) if m.contains("Grid dimensions too large"));
    assert!(too_large(extract_qp_grid(&[], &sps, 26).unwrap_err()));
    assert!(too_large(extract_mv_grid(&[], &sps).unwrap_err()));
    // The largest SPS parse_sps accepts is fine.
    sps.pic_width_in_luma_samples = 16384;
    sps.pic_height_in_luma_samples = 16384;
    let qp = extract_qp_grid(&[], &sps, 26).unwrap();
    assert_eq!(qp.qp.len(), (qp.grid_w * qp.grid_h) as usize);
    let mv = extract_mv_grid(&[], &sps).unwrap();
    assert_eq!(mv.mv_l0.len(), 1024 * 1024);
}

/// The P frames of the static clip are all skip (x265 CSV, see ctu_scan_test): the MV grid
/// has Skip blocks with zero L0 and missing L1 vectors, filled from both slice segments of a
/// picture.
#[test]
fn mv_grid_of_an_all_skip_picture_is_skip_blocks() {
    let data = clip("hevc_x265_skip_wpp_sao_64x64.hevc");
    let stream = parse_hevc(&data).unwrap();
    let sps = &stream.sps_map[&0];
    let params: Vec<NalUnit> = stream
        .nal_units
        .iter()
        .filter(|n| {
            matches!(
                n.nal_type(),
                NalUnitType::VpsNut | NalUnitType::SpsNut | NalUnitType::PpsNut
            )
        })
        .cloned()
        .collect();
    let mut checked = 0;
    for pic in stream.pictures() {
        let first = &stream.slices[pic.start];
        if first.header.slice_type == SliceType::I {
            continue;
        }
        let mut nals = params.clone();
        nals.extend(
            stream.slices[pic.clone()]
                .iter()
                .map(|s| stream.nal_units[s.nal_index].clone()),
        );
        assert!(pic.len() >= 2, "two slice segments per picture");
        let g = extract_mv_grid(&nals, sps).unwrap();
        assert_eq!(g.mv_l0.len(), 16);
        assert!(g
            .mode
            .as_ref()
            .unwrap()
            .iter()
            .all(|m| *m == BlockMode::Skip));
        assert!(g
            .mv_l0
            .iter()
            .all(|mv| *mv == bitvue_engine::mv_overlay::MotionVector::ZERO));
        assert!(g
            .mv_l1
            .iter()
            .all(|mv| *mv == bitvue_engine::mv_overlay::MotionVector::MISSING));
        checked += 1;
    }
    assert!(checked > 0);
}

/// Consistency of two grids: every 16x16 block of the MV grid has the mode of the CTU that holds
/// it in the prediction mode grid (0 Intra, 1 Inter, 2 Skip), for pictures whose CTUs differ.
#[test]
fn mv_grid_blocks_take_the_mode_of_their_ctu() {
    let mut mixed = 0;
    for name in [
        "hevc_x265_skip_corner_lossless_64x64.hevc",
        "hevc_x265_cra_poc100_64x32.hevc",
        "hevc_test.hevc",
    ] {
        let stream = parse_hevc(&clip(name)).unwrap();
        let sps = &stream.sps_map[&0];
        let params: Vec<NalUnit> = stream
            .nal_units
            .iter()
            .filter(|n| !n.is_vcl())
            .cloned()
            .collect();
        for pic in stream.pictures() {
            let mut nals = params.clone();
            nals.extend(
                stream.slices[pic]
                    .iter()
                    .map(|s| stream.nal_units[s.nal_index].clone()),
            );
            let mv = extract_mv_grid(&nals, sps).unwrap();
            let (_, _, ctu, _, ctu_modes) = extract_prediction_mode_grid(&nals, sps).unwrap();
            let ctu_cols = sps.pic_width_in_luma_samples.div_ceil(ctu);
            let modes = mv.mode.unwrap();
            assert_eq!(modes.len(), (mv.grid_w * mv.grid_h) as usize);
            for (i, m) in modes.iter().enumerate() {
                let (bx, by) = (i as u32 % mv.grid_w * 16, i as u32 / mv.grid_w * 16);
                let want = match ctu_modes[(by / ctu * ctu_cols + bx / ctu) as usize] {
                    Some(0) => BlockMode::Intra,
                    Some(1) => BlockMode::Inter,
                    Some(2) => BlockMode::Skip,
                    other => panic!("{other:?}"),
                };
                // Larger CTUs: blocks land in CTU order, not at their place (#1114).
                if ctu == 16 {
                    assert_eq!(*m, want, "{name} block {i}");
                }
            }
            if modes.iter().any(|m| *m != modes[0]) {
                mixed += 1;
            }
        }
    }
    assert!(mixed > 0);
}

/// The P picture of the 64x32 clip whose left CTU (32x32) is skipped and the right one is not.
fn cra_poc100_mixed_picture() -> (Vec<BlockMode>, u32) {
    let stream = parse_hevc(&clip("hevc_x265_cra_poc100_64x32.hevc")).unwrap();
    let sps = &stream.sps_map[&0];
    let params: Vec<NalUnit> = stream
        .nal_units
        .iter()
        .filter(|n| !n.is_vcl())
        .cloned()
        .collect();
    for pic in stream.pictures() {
        let mut nals = params.clone();
        nals.extend(
            stream.slices[pic]
                .iter()
                .map(|s| stream.nal_units[s.nal_index].clone()),
        );
        let (_, _, _, _, ctu_modes) = extract_prediction_mode_grid(&nals, sps).unwrap();
        if ctu_modes == [Some(2), Some(1)] {
            let mv = extract_mv_grid(&nals, sps).unwrap();
            return (mv.mode.unwrap(), mv.grid_w);
        }
    }
    panic!("no picture with a Skip CTU then an Inter CTU");
}

/// Today the 16x16 blocks of a 32x32 CTU are pushed in CTU order and read as raster rows: the
/// skipped left CTU fills the top block row (#1114).
#[test]
fn mv_grid_blocks_of_large_ctus_are_in_ctu_order_as_read_today() {
    use BlockMode::{Inter, Skip};
    let (modes, grid_w) = cra_poc100_mixed_picture();
    assert_eq!(grid_w, 4);
    assert_eq!(modes, [Skip, Skip, Skip, Skip, Inter, Inter, Inter, Inter]);
}

#[test]
#[ignore = "#1114: MV grid blocks of CTUs larger than 16x16 are not placed at their position"]
fn mv_grid_blocks_of_large_ctus_are_at_their_place_1114() {
    use BlockMode::{Inter, Skip};
    let (modes, _) = cra_poc100_mixed_picture();
    assert_eq!(modes, [Skip, Skip, Inter, Inter, Skip, Skip, Inter, Inter]);
}

// ---------------------------------------------------------------------------
// Syntax tree optional fields
// ---------------------------------------------------------------------------

fn find<'a>(n: &'a SyntaxNode, name: &str) -> Option<&'a SyntaxNode> {
    if n.name == name {
        return Some(n);
    }
    n.children.iter().find_map(|c| find(c, name))
}

/// VPS timing with a zero value has no frame_rate field (and the stream no Frame Rate); a PPS
/// with tiles has num_tiles.
#[test]
fn syntax_tree_shows_frame_rate_and_tiles_only_when_known() {
    let unit = |t: NalUnitType| NalUnit {
        header: NalUnitHeader {
            nal_unit_type: t,
            nuh_layer_id: 0,
            nuh_temporal_id_plus1: 1,
        },
        offset: 0,
        size: 2,
        payload: vec![],
        raw_payload: vec![],
    };
    for (units, scale, fps) in [
        (0u32, 50u32, None),
        (1, 0, None),
        (2, 50, Some("25.00 fps")),
    ] {
        let vps = Vps {
            timing_info: Some(TimingInfo {
                num_units_in_tick: units,
                time_scale: scale,
                ..TimingInfo::default()
            }),
            ..Vps::default()
        };
        let pps = Pps {
            tiles_enabled_flag: true,
            tile_config: Some(bitvue_hevc::pps::TileConfig {
                num_tile_columns_minus1: 1,
                num_tile_rows_minus1: 2,
                uniform_spacing_flag: true,
                ..Default::default()
            }),
            ..Pps::default()
        };
        let stream = HevcStream {
            nal_units: vec![unit(NalUnitType::VpsNut), unit(NalUnitType::PpsNut)],
            vps_map: HashMap::from([(0, vps)]),
            sps_map: HashMap::new(),
            pps_map: HashMap::from([(0, pps)]),
            slices: vec![],
        };
        let tree = build_syntax_tree(&stream);
        let timing = find(&tree, "timing_info").unwrap();
        assert_eq!(timing.children.len(), 2 + usize::from(fps.is_some()));
        assert_eq!(
            find(timing, "frame_rate").and_then(|n| n.value.as_deref()),
            fps
        );
        assert_eq!(
            find(&tree, "Frame Rate").and_then(|n| n.value.as_deref()),
            fps
        );
        assert_eq!(
            find(&tree, "num_tiles").and_then(|n| n.value.as_deref()),
            Some("2x3")
        );
    }
}

bitvue_test_alloc::install!();
