//! JPEG XS NLT on real codestreams, the overlay builders, syntax entries, truncation and
//! writer → parser round trips (#909).
//!
//! SVT-JPEG-XS cannot encode an NLT marker, so `jpegxs_svt_64x32_nlt_{quadratic,extended}.jxs`
//! are the first codestream of `jpegxs_svt_64x32_422_10bit.jxs` with an NLT segment inserted in
//! front of the SLH and Lcod updated (`test_data/README.md`). Oracle: `SvtJpegxsDecApp` decodes
//! both, and its output differs from the source codestream's (MD5 below), so it read the NLT
//! segment (`ParseHeader.c` `get_nonlinearity`: Tnlt u8; 1: sigma u1 alpha u15; 2: T1 u32, T2 u32,
//! E u8) and applied it. CTS (Cpih 3) has no encoder or decoder here: its layout (`get_cts`:
//! reserved u4, Cf u4, e1 u4, e2 u4) is pinned by the round trip below only.
//!
//! | clip | SvtJpegxsDecApp output MD5 |
//! |---|---|
//! | source (first codestream) | `00f5df7c8c6aa24728b82c8294d81903` |
//! | nlt_quadratic (sigma 1, alpha 5) | `0829f71740aab1ab98b33eae21dee122` |
//! | nlt_extended (T1 256, T2 0x1234, E 3) | `0542ef9b819fee472d4e0ecafc1408dc` |

bitvue_test_alloc::install!();

use bitvue_jpegxs::syntax::frame_syntax;
use bitvue_jpegxs::{
    extract_jpegxs_frames, extract_mct_info, extract_nlt_info, extract_precinct_map,
    extract_transform_map, markers, parse_cdt, parse_cts, parse_nlt, parse_pih, scan_markers,
    CtsParams, JpegXsFrame, NltType,
};
use proptest::prelude::*;

const SRC: &[u8] = include_bytes!("../../../test_data/jpegxs_svt_64x32_422_10bit.jxs");
const RCT: &[u8] = include_bytes!("../../../test_data/jpegxs_svt_70x38_rgb_rct.jxs");
const NLT_Q: &[u8] = include_bytes!("../../../test_data/jpegxs_svt_64x32_nlt_quadratic.jxs");
const NLT_E: &[u8] = include_bytes!("../../../test_data/jpegxs_svt_64x32_nlt_extended.jxs");

// ── NLT on real codestreams ──────────────────────────────────────────────────

#[test]
fn nlt_codestreams_report_their_nonlinearity() {
    for (clip, seg_len, want) in [
        (
            NLT_Q,
            7,
            NltType::Quadratic {
                sigma: true,
                alpha: 5,
            },
        ),
        (
            NLT_E,
            14,
            NltType::Extended {
                t1: 256,
                t2: 0x1234,
                e: 3,
            },
        ),
    ] {
        // Header walk: SOC CAP PIH CDT WGT NLT SLH EOC; the NLT sits where the SLH was (110).
        let segs = scan_markers(clip);
        let names: Vec<&str> = segs.iter().map(|s| s.name()).collect();
        assert_eq!(
            names,
            ["SOC", "CAP", "PIH", "CDT", "WGT", "NLT", "SLH", "EOC"]
        );
        let nlt = &segs[5];
        assert_eq!((nlt.marker, nlt.offset), (markers::NLT, 110));
        assert_eq!(segs[6].offset, 110 + seg_len);
        assert_eq!(parse_nlt(nlt.data).unwrap().nlt_type, want);
        // Lcod covers the inserted segment: one codestream, SOC to EOC.
        let pih = parse_pih(segs[2].data).unwrap();
        assert_eq!(pih.lcod as usize, clip.len());
        assert_eq!(clip.len(), 768 + seg_len);
        let r = extract_jpegxs_frames(clip, 0).unwrap();
        assert_eq!(r.parse_errors, 0);
        assert_eq!(r.frames.len(), 1);
        let f = &r.frames[0];
        assert!(f.nlt_present);
        assert_eq!(
            (f.size, f.width, f.height, f.num_comps),
            (clip.len(), 64, 32, 3)
        );
        let info = extract_nlt_info(f);
        assert!(info.present);
        // The NLT segment's type and parameters, nothing per component.
        assert_eq!(info.nlt, Some(want));
        assert_eq!(f.nlt, Some(want));
        // Everything but the NLT segment and Lcod (bytes 12..16: Lcod after the PIH marker at 8 and Lpih) equals the source codestream.
        let mut back = clip[..110].to_vec();
        back.extend(&clip[110 + seg_len..]);
        back[12..16].copy_from_slice(&768u32.to_be_bytes());
        assert_eq!(back, &SRC[..768]);
    }
}

#[test]
fn codestreams_without_nlt_have_no_nlt_info() {
    for clip in [SRC, RCT] {
        for f in extract_jpegxs_frames(clip, 0).unwrap().frames {
            let info = extract_nlt_info(&f);
            assert!(!info.present);
            assert_eq!(info.nlt, None);
        }
    }
}

#[test]
fn unknown_nlt_type_is_kept_but_svt_rejects_it() {
    // SVT-JPEG-XS fails the codestream on a Tnlt other than 1 or 2; the parser keeps the frame
    // and reports Unknown with nlt_present set.
    let mut d = NLT_Q.to_vec();
    d[114] = 3; // Tnlt
    let segs = scan_markers(&d);
    assert_eq!(
        parse_nlt(segs[5].data).unwrap().nlt_type,
        NltType::Unknown(3)
    );
    let r = extract_jpegxs_frames(&d, 0).unwrap();
    assert_eq!(r.parse_errors, 0);
    assert!(r.frames[0].nlt_present);
    assert_eq!(
        extract_nlt_info(&r.frames[0]).nlt,
        Some(NltType::Unknown(3))
    );
    // A Tnlt 2 segment cut to 8 parameter bytes does not parse: an error, no NLT.
    let mut short = NLT_E[..110].to_vec();
    short.extend([0xFF, 0x16, 0x00, 0x0B, 2, 0, 0, 1, 0, 0, 0, 0x12, 0x34]);
    short.extend(&NLT_E[110 + 14..]);
    let lcod = short.len() as u32;
    short[12..16].copy_from_slice(&lcod.to_be_bytes());
    let r = extract_jpegxs_frames(&short, 0).unwrap();
    assert_eq!(r.parse_errors, 1);
    assert!(!r.frames[0].nlt_present);
    assert_eq!(extract_nlt_info(&r.frames[0]).nlt, None);
}

// ── overlays on real codestreams ─────────────────────────────────────────────

#[test]
fn precinct_map_of_real_codestreams() {
    // Every precinct read; the sizes add up to the codestream minus SOC, the header segments,
    // the SLHs and the EOC.
    for (clip, cols, rows) in [(SRC, 1, 8), (RCT, 1, 19), (NLT_Q, 1, 8), (NLT_E, 1, 8)] {
        for f in extract_jpegxs_frames(clip, 0).unwrap().frames {
            let m = extract_precinct_map(clip, &f).unwrap();
            assert_eq!((m.cols, m.rows), (cols, rows));
            assert_eq!(
                (m.precinct_w, m.precinct_h),
                (f.precinct_width, f.precinct_height)
            );
            assert!(m.bits.iter().all(Option::is_some));
            let segs = scan_markers(&clip[f.offset..f.offset + f.size]);
            let slh = segs
                .iter()
                .find(|s| s.marker == markers::SLH)
                .unwrap()
                .offset;
            let coded: u64 = m.bits.iter().map(|b| u64::from(b.unwrap()) / 8).sum();
            let slices = f.num_slices as u64 * 6;
            assert_eq!(slh as u64 + slices + coded + 2, f.size as u64);
        }
    }
}

fn frame(dh: u8, dv: u8, comps: u8, mct: &str) -> JpegXsFrame {
    let mut f = extract_jpegxs_frames(SRC, 1).unwrap().frames.remove(0);
    (f.decomp_h, f.decomp_v, f.num_comps) = (dh, dv, comps);
    f.mct_type = mct.to_string();
    f
}

#[test]
fn transform_map_is_the_band_layout_of_the_header() {
    for (dh, dv) in [
        (0u8, 0u8),
        (1, 0),
        (1, 1),
        (2, 2),
        (5, 2),
        (15, 15),
        (15, 0),
    ] {
        let t = extract_transform_map(&frame(dh, dv, 3, "None")).unwrap();
        assert_eq!((t.decomp_h, t.decomp_v), (dh, dv));
        // 2 x Nly + Nlx + 1 bands: three per 2D level, one per horizontal-only level, the low band.
        let (nlx, nly) = (usize::from(dh), usize::from(dv));
        assert_eq!(t.nodes.len(), 3 * nly + (nlx - nly) + 1, "{dh} {dv}");
        let low = t.nodes.last().unwrap();
        let name = if dv > 0 { "LL" } else { "L" };
        assert_eq!((low.name.as_str(), low.level), (name, dh));
        let (w, h) = (0.5f32.powi(nlx as i32), 0.5f32.powi(nly as i32));
        assert_eq!((low.x, low.y, low.w, low.h), (0.0, 0.0, w, h));
        // The bands tile the unit square.
        let area: f32 = t.nodes.iter().map(|n| n.w * n.h).sum();
        assert!((area - 1.0).abs() < 1e-6);
        for (i, n) in t.nodes[..3 * nly].iter().enumerate() {
            let level = i / 3;
            let half = 0.5f32.powi(level as i32 + 1);
            let want = [
                (format!("LH{}", level + 1), half, 0.0),
                (format!("HL{}", level + 1), 0.0, half),
                (format!("HH{}", level + 1), half, half),
            ][i % 3]
                .clone();
            assert_eq!((n.name.clone(), n.x, n.y), want);
            assert_eq!((n.w, n.h, usize::from(n.level)), (half, half, level));
        }
        for (k, n) in t.nodes[3 * nly..t.nodes.len() - 1].iter().enumerate() {
            let level = nly + k;
            let half = 0.5f32.powi(level as i32 + 1);
            assert_eq!(n.name, format!("H{}", level + 1));
            assert_eq!((n.x, n.y, n.w, n.h), (half, 0.0, half, h));
            assert_eq!(usize::from(n.level), level);
        }
    }
    // Nly > Nlx: the reference decoder rejects it, no layout.
    assert!(extract_transform_map(&frame(1, 2, 3, "None")).is_none());
    // The real clip: Nlx 5, Nly 2.
    let f = &extract_jpegxs_frames(SRC, 0).unwrap().frames[0];
    let names: Vec<String> = extract_transform_map(f)
        .unwrap()
        .nodes
        .into_iter()
        .map(|n| n.name)
        .collect();
    assert_eq!(
        names,
        ["LH1", "HL1", "HH1", "LH2", "HL2", "HH2", "H3", "H4", "H5", "LL"]
    );
}

#[test]
fn mct_info_for_every_colour_transform() {
    // RCT on the real clip: SvtJpegxsDecApp "Colour Transform (Cpih): Enabled (RCT)".
    let f = &extract_jpegxs_frames(RCT, 0).unwrap().frames[0];
    let m = extract_mct_info(f);
    assert_eq!((m.mct_type.as_str(), m.num_comps), ("Rct", 3));
    assert_eq!(m.reversible, Some(true));
    // Anything but RCT: not known to be reversible or not.
    for mct in ["None", "StarTetrix", "Unknown(2)"] {
        for comps in [0u8, 1, 4] {
            let m = extract_mct_info(&frame(5, 2, comps, mct));
            assert_eq!((m.mct_type.as_str(), m.num_comps), (mct, comps));
            assert_eq!(m.reversible, None);
        }
    }
}

#[test]
fn syntax_entries_mirror_the_frame() {
    let f = &extract_jpegxs_frames(NLT_Q, 0).unwrap().frames[0];
    let e = frame_syntax(f);
    let kv: Vec<(&str, &str)> = e
        .iter()
        .map(|x| (x.key.as_str(), x.value.as_str()))
        .collect();
    assert_eq!(
        kv,
        [
            ("Width", "64"),
            ("Height", "32"),
            ("NumComps", "3"),
            ("BitDepth", "10"),
            ("DecompH", "5"),
            ("DecompV", "2"),
            ("PrecinctCols", "1"),
            ("PrecinctRows", "8"),
            ("BppX1000", f.bpp_x1000.to_string().as_str()),
            ("Profile", "0x4A44"),
            ("MCTType", "None"),
            ("NLTPresent", "true"),
            ("NumSlices", "2"),
        ]
    );
    assert!(e.iter().all(|x| x.byte_offset.is_none()));
}

#[test]
fn marker_names() {
    let all = [
        (markers::SOC, "SOC"),
        (markers::EOC, "EOC"),
        (markers::PIH, "PIH"),
        (markers::CDT, "CDT"),
        (markers::WGT, "WGT"),
        (markers::COM, "COM"),
        (markers::NLT, "NLT"),
        (markers::CWD, "CWD"),
        (markers::CTS, "CTS"),
        (markers::CRG, "CRG"),
        (markers::SLH, "SLH"),
        (markers::CAP, "CAP"),
        (0xFF1A, "UNK"),
        (0xFF00, "UNK"),
    ];
    for (m, name) in all {
        // Every non-standalone marker as a 2-byte-payload segment of a header.
        let mut d = vec![0xFF, 0x10];
        d.extend(m.to_be_bytes());
        if m != markers::SOC && m != markers::EOC {
            d.extend([0x00, 0x04, 0xAB, 0xCD]);
        }
        let segs = scan_markers(&d);
        let seg = segs.iter().find(|s| s.marker == m).expect("segment");
        assert_eq!(seg.name(), name, "{m:#x}");
    }
}

#[test]
fn bytes_that_are_not_a_marker_abandon_the_header() {
    // SOC then 12 34 00 04 AB CD (a segment with a valid length but no FF prefix): the codestream
    // is dropped and the scan resumes at the next SOC.
    let mut d = vec![0xFF, 0x10, 0x12, 0x34, 0x00, 0x04, 0xAB, 0xCD];
    d.extend(&SRC[..768]);
    let segs = scan_markers(&d);
    assert_eq!((segs[0].marker, segs[0].offset), (markers::SOC, 0));
    assert_eq!((segs[1].marker, segs[1].offset), (markers::SOC, 8));
    assert!(segs.iter().all(|s| s.marker >> 8 == 0xFF));
    assert_eq!(segs.len(), 1 + scan_markers(&SRC[..768]).len());
}

#[test]
fn lcod_ending_inside_the_first_slh_is_not_the_end() {
    // SLH payload set to FF 11 and Lcod to the end of the SLH (116): the EOC Lcod points at lies
    // inside the header, so the end is the real EOC at 766.
    let mut d = SRC[..768].to_vec();
    d[114..116].copy_from_slice(&[0xFF, 0x11]);
    d[12..16].copy_from_slice(&116u32.to_be_bytes());
    let segs = scan_markers(&d);
    let eoc = segs.last().unwrap();
    assert_eq!((eoc.marker, eoc.offset), (markers::EOC, 766));
    assert_eq!(segs.iter().filter(|s| s.marker == markers::EOC).count(), 1);
    let r = extract_jpegxs_frames(&d, 0).unwrap();
    assert_eq!((r.frames.len(), r.frames[0].size), (1, 768));
}

// ── truncation ───────────────────────────────────────────────────────────────

#[test]
fn every_prefix_of_every_clip_is_a_prefix_of_the_full_parse() {
    for clip in [SRC, RCT, NLT_Q, NLT_E] {
        let full = extract_jpegxs_frames(clip, 0).unwrap();
        let full_segs: Vec<(u16, usize)> = scan_markers(clip)
            .iter()
            .map(|s| (s.marker, s.offset))
            .collect();
        for k in 0..=clip.len() {
            let r = extract_jpegxs_frames(&clip[..k], 0).unwrap();
            // A frame needs its EOC: only whole codestreams, each the full parse's.
            for (a, b) in r.frames.iter().zip(&full.frames) {
                assert_eq!(
                    (a.offset, a.size, a.nlt_present),
                    (b.offset, b.size, b.nlt_present)
                );
            }
            assert!(r.frames.len() <= full.frames.len());
            let segs: Vec<(u16, usize)> = scan_markers(&clip[..k])
                .iter()
                .map(|s| (s.marker, s.offset))
                .collect();
            // Header segments are a prefix of the full walk, up to the EOC that the cut moves.
            let n = segs.iter().take_while(|s| s.0 != markers::EOC).count();
            assert_eq!(segs[..n], full_segs[..n], "prefix {k}");
        }
    }
}

// ── round trips ──────────────────────────────────────────────────────────────

proptest! {
    #[test]
    fn pih_round_trips(
        lcod in any::<u32>(), ppih in any::<u16>(), plev in any::<u16>(), wf in any::<u16>(),
        hf in any::<u16>(), cw in any::<u16>(), hsl in any::<u16>(), nc in any::<u8>(),
        ng in any::<u8>(), ss in any::<u8>(), bw in any::<u8>(), fq in 0u8..16, br in 0u8..16,
        fslc in 0u8..2, ppoc in 0u8..8, cpih in 0u8..16, nlx in 0u8..16, nly in 0u8..16,
        lh in any::<bool>(), rl in any::<bool>(), qpih in 0u8..4, fs in 0u8..4, rm in 0u8..4,
    ) {
        let mut d = Vec::new();
        d.extend(lcod.to_be_bytes());
        for v in [ppih, plev, wf, hf, cw, hsl] {
            d.extend(v.to_be_bytes());
        }
        d.extend([nc, ng, ss, bw, fq << 4 | br, fslc << 7 | ppoc << 4 | cpih, nlx << 4 | nly]);
        d.push(u8::from(lh) << 7 | u8::from(rl) << 6 | qpih << 4 | fs << 2 | rm);
        let p = parse_pih(&d).unwrap();
        prop_assert_eq!((p.lcod, p.profile, p.level), (lcod, ppih, plev));
        prop_assert_eq!((p.width, p.height), (u32::from(wf), u32::from(hf)));
        prop_assert_eq!((p.precinct_width_units, p.slice_height_precincts), (cw, hsl));
        prop_assert_eq!((p.num_comps, p.coeff_group_size, p.significance_group_size, p.wavelet_bits), (nc, ng, ss, bw));
        prop_assert_eq!((p.fractional_bits, p.raw_bits), (fq, br));
        prop_assert_eq!((p.slice_coding_mode, p.progression_order, p.colour_transform), (fslc, ppoc, cpih));
        prop_assert_eq!((p.decomp.horizontal, p.decomp.vertical), (nlx, nly));
        prop_assert_eq!((p.long_header, p.raw_per_packet), (lh, rl));
        prop_assert_eq!((p.quantizer, p.sign_handling, p.run_mode), (qpih, fs, rm));
        // Every shorter payload is an error.
        for k in 0..d.len() {
            prop_assert!(parse_pih(&d[..k]).is_err());
        }
    }

    #[test]
    fn cdt_round_trips(comps in proptest::collection::vec((any::<u8>(), 0u8..16, 0u8..16), 0..8), extra in 0usize..3) {
        let mut d: Vec<u8> = comps.iter().flat_map(|&(bc, sx, sy)| [bc, sx << 4 | sy]).collect();
        d.extend(std::iter::repeat_n(0xEE, extra));
        let got = parse_cdt(&d, comps.len()).unwrap();
        let want: Vec<(u8, u8, u8)> = got.iter().map(|c| (c.bit_depth, c.sx, c.sy)).collect();
        prop_assert_eq!(want, comps.clone());
        if !comps.is_empty() {
            prop_assert!(parse_cdt(&d[..2 * comps.len() - 1], comps.len()).is_err());
        }
    }

    #[test]
    fn nlt_round_trips(sigma in any::<bool>(), alpha in 0u16..0x8000, t1 in any::<u32>(), t2 in any::<u32>(), e in any::<u8>()) {
        let v = u16::from(sigma) << 15 | alpha;
        let mut q = vec![1u8];
        q.extend(v.to_be_bytes());
        prop_assert_eq!(parse_nlt(&q).unwrap().nlt_type, NltType::Quadratic { sigma, alpha });
        let mut x = vec![2u8];
        x.extend(t1.to_be_bytes());
        x.extend(t2.to_be_bytes());
        x.push(e);
        prop_assert_eq!(parse_nlt(&x).unwrap().nlt_type, NltType::Extended { t1, t2, e });
        for k in 1..q.len() {
            prop_assert!(parse_nlt(&q[..k]).is_err());
        }
        for k in 1..x.len() {
            prop_assert!(parse_nlt(&x[..k]).is_err());
        }
    }

    #[test]
    fn cts_round_trips(rsv in 0u8..16, cf in 0u8..16, e1 in 0u8..16, e2 in 0u8..16) {
        let d = [rsv << 4 | cf, e1 << 4 | e2];
        prop_assert_eq!(parse_cts(&d).unwrap(), CtsParams { cf, e1, e2 });
        prop_assert!(parse_cts(&d[..1]).is_err());
    }

    #[test]
    fn mutated_real_codestreams_never_panic(at in 0usize..1330, v in any::<u8>(), cut in 0usize..1330) {
        let mut d = RCT.to_vec();
        d[at] = v;
        d.truncate(cut.max(1));
        let r = extract_jpegxs_frames(&d, 0).unwrap();
        for f in &r.frames {
            let _ = extract_precinct_map(&d, f);
            let _ = extract_transform_map(f);
            let _ = extract_mct_info(f);
            let _ = extract_nlt_info(f);
            let _ = frame_syntax(f);
        }
    }
}
