//! Golden digests of the whole parser output on every H.266 clip, recorded before the long
//! parse functions were split (#648): SPS/PPS (with `check_with_sps`), APS, picture headers,
//! slice headers, the CTUs of every picture, the QP/MV/partition grids and the decode outcome,
//! as `Debug` text.
//! The same walk runs on damaged copies of each clip (each NAL unit truncated or with a bit
//! flipped, the byte stream cut short), so error paths are pinned too.
//!
//! Re-recorded for the full CTU walk (#1137 step 4) after comparing the walk text of every
//! clip against the previous revision line by line (`GOLDEN_DUMP`); every difference fell in
//! one of these categories, nothing else changed:
//!
//! - `CodingUnit` gains `qp_y` (QpY, 8.7.1) on every coding unit (363 CTUs).
//! - CTUs parsed further: more coding units after the previous stop (a prefix of the new
//!   list), `complete` false → true (154), stops at intra prediction syntax (15), residual
//!   coding (30) and the substreams depending on them (6) gone.
//! - QP grid: `QP_MISSING` → the parsed QpY (140 CTUs); no known value changed.
//! - MV grid modes: `None` → the parsed CU's mode (1297 blocks); 16 blocks of 16x16 holding
//!   several CUs now show the last CU parsed in them (Inter → Skip/Intra, Intra → IntraBc).
//! - Partition grid: more blocks, a superset of the previous ones (40 pictures).
//! - Decode outcome: `end_conformant` false → true and `units_decoded` up to every CTU
//!   (40 pictures).
//! - The damaged copies' digests follow from the above.
//!
//! To re-record after an intentional output change, run with `GOLDEN_PRINT=1`;
//! `GOLDEN_DUMP=<dir>` writes each clip's walk text there, to compare two revisions.

bitvue_test_alloc::install!();

use bitvue_vvc::aps::parse_alf_aps;
use bitvue_vvc::overlay_extraction::picture_slices;
use bitvue_vvc::{
    decode_outcome, extract_mv_grid, extract_partition_grid, extract_qp_grid, parse_nal_units,
    parse_picture_header, parse_pps, parse_slice_header, parse_sps,
    remove_emulation_prevention_bytes, NalUnit, NalUnitType, ParameterSets, PictureHeader,
};
use std::fmt::Write;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Every `.266` clip in `test_data/`, and the 10-bit sample of the decoder fixtures.
fn clips() -> Vec<(String, Vec<u8>)> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(root().join("test_data"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "266"))
        .collect();
    paths.push(root().join("crates/bitvue-decode/tests/fixtures/vvc/sample_176x144_9f_10bit.266"));
    paths.sort();
    paths
        .into_iter()
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            (name, std::fs::read(&p).unwrap())
        })
        .collect()
}

/// Every parse in NAL unit order, with the parameter sets received so far.
fn header_walk(units: &[NalUnit], out: &mut String) {
    let mut ps = ParameterSets::default();
    let mut ph: Option<PictureHeader> = None;
    for (i, nal) in units.iter().enumerate() {
        match nal.nal_type() {
            NalUnitType::SpsNut => {
                let r = parse_sps(&nal.payload);
                writeln!(out, "{i} SPS {r:?}").unwrap();
                if let Ok(s) = r {
                    ps.sps.insert(s.sps_seq_parameter_set_id, s);
                }
            }
            NalUnitType::PpsNut => {
                let r = parse_pps(&nal.payload);
                writeln!(out, "{i} PPS {r:?}").unwrap();
                if let Ok(p) = r {
                    if let Some(s) = ps.sps.get(&p.pps_seq_parameter_set_id) {
                        writeln!(out, "{i} PPS check {:?}", p.check_with_sps(s)).unwrap();
                    }
                    ps.pps.insert(p.pps_pic_parameter_set_id, p);
                }
            }
            NalUnitType::PrefixApsNut | NalUnitType::SuffixApsNut => {
                let r = parse_alf_aps(&nal.payload);
                writeln!(out, "{i} APS {r:?}").unwrap();
                if let Ok(Some(a)) = r {
                    ps.alf_aps.insert(a.aps_adaptation_parameter_set_id, a);
                }
            }
            NalUnitType::PhNut => {
                let r = parse_picture_header(&nal.payload, &ps);
                writeln!(out, "{i} PH {r:?}").unwrap();
                ph = r.ok();
            }
            t if t.is_vcl() => {
                let r = parse_slice_header(&nal.payload, t, ph.as_ref(), &ps);
                writeln!(out, "{i} SH {r:?}").unwrap();
            }
            _ => {}
        }
    }
}

/// The picture starting at each PH or slice NAL unit, with the parameter sets before it.
fn picture_walk(units: &[NalUnit], out: &mut String) {
    let none = ParameterSets::default();
    for i in 0..units.len() {
        let t = units[i].nal_type();
        if !(t == NalUnitType::PhNut || t.is_vcl()) {
            continue;
        }
        let mut window: Vec<NalUnit> = units[..i]
            .iter()
            .filter(|u| {
                matches!(
                    u.nal_type(),
                    NalUnitType::SpsNut
                        | NalUnitType::PpsNut
                        | NalUnitType::PrefixApsNut
                        | NalUnitType::SuffixApsNut
                )
            })
            .cloned()
            .collect();
        window.extend(units[i..].iter().cloned());
        let Some(pic) = picture_slices(&window, &none) else {
            writeln!(out, "{i} picture none").unwrap();
            continue;
        };
        writeln!(out, "{i} picture {:?} {:?} {:?}", pic.sps, pic.pps, pic.ph).unwrap();
        let mut aps: Vec<_> = pic.alf_aps.iter().collect();
        aps.sort_by_key(|(k, _)| **k);
        writeln!(out, "{i} alf_aps {aps:?}").unwrap();
        for (nal, sh) in &pic.slices {
            writeln!(out, "{i} slice {} {sh:?}", nal.offset).unwrap();
            writeln!(out, "{i} ctus {:?}", pic.ctus(nal, sh)).unwrap();
        }
        writeln!(out, "{i} qp {:?}", extract_qp_grid(&window, &none)).unwrap();
        writeln!(out, "{i} mv {:?}", extract_mv_grid(&window, &none)).unwrap();
        writeln!(out, "{i} part {:?}", extract_partition_grid(&window, &none)).unwrap();
        writeln!(out, "{i} outcome {:?}", decode_outcome(&window, &none)).unwrap();
    }
}

/// The full output text for `units`; a panic is recorded, not propagated.
fn walk(units: &[NalUnit]) -> String {
    let mut out = String::new();
    let r = catch_unwind(AssertUnwindSafe(|| {
        header_walk(units, &mut out);
        picture_walk(units, &mut out);
    }));
    if let Err(e) = r {
        let msg = e
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default();
        writeln!(out, "PANIC {msg}").unwrap();
    }
    out
}

fn with_raw(nal: &NalUnit, raw: Vec<u8>) -> NalUnit {
    NalUnit {
        payload: remove_emulation_prevention_bytes(&raw),
        raw_payload: raw,
        ..nal.clone()
    }
}

/// Damaged copies: each NAL unit cut to 0, 1/4, 1/2 and 3/4 of its payload, or with one bit
/// flipped at four places; the byte stream cut at each eighth.
fn damaged(data: &[u8], units: &[NalUnit]) -> String {
    let mut out = String::new();
    for (j, nal) in units.iter().enumerate() {
        let raw = &nal.raw_payload;
        let mut variants: Vec<Vec<u8>> =
            (0..4).map(|k| raw[..raw.len() * k / 4].to_vec()).collect();
        let step = (raw.len() / 4).max(1);
        for p in (0..raw.len()).step_by(step).take(4) {
            let mut v = raw.clone();
            v[p] ^= 0x10;
            variants.push(v);
        }
        for (k, v) in variants.into_iter().enumerate() {
            let mut copy = units.to_vec();
            copy[j] = with_raw(nal, v);
            let text = walk(&copy);
            if let Some(p) = text.find("PANIC") {
                eprintln!("nal {j} variant {k}: {}", &text[p..]);
            }
            writeln!(out, "nal {j} variant {k} {:016x}", fnv1a(text.as_bytes())).unwrap();
        }
    }
    for k in 1..8 {
        let cut = &data[..data.len() * k / 8];
        let text = match parse_nal_units(cut) {
            Ok(u) => walk(&u),
            Err(e) => format!("{e:?}"),
        };
        writeln!(out, "cut {k} {:016x}", fnv1a(text.as_bytes())).unwrap();
    }
    out
}

/// `(clip, digest of the walk, digest of the damaged copies' walks)`.
const GOLDEN: &[(&str, u64, u64)] = &[
    (
        "sample_176x144_9f_10bit.266",
        0x05150fbed27aa92d,
        0xd4cec4828d5402d2,
    ),
    (
        "vvc_vtm_128x128_ra.266",
        0x37adb084571a8e3d,
        0xa1852286f2aa43d9,
    ),
    (
        "vvc_vtm_128x64_alf_b.266",
        0x68216fe940d538f5,
        0xb69fbc9c3b21fa86,
    ),
    (
        "vvc_vtm_128x64_alf_p.266",
        0xcc60658500ff6ef2,
        0xc7b857047a8665c9,
    ),
    (
        "vvc_vtm_128x64_mts_zero_out.266",
        0x9385719fe1b1df29,
        0x818e90911633895a,
    ),
    (
        "vvc_vtm_128x64_subpics_wpp.266",
        0x5d7421384258df2d,
        0xd590c4f0b46de265,
    ),
    (
        "vvc_vtm_64x64_422_12bit_rext.266",
        0x306bdfa6ed4b2f73,
        0x7102d08c09ad2488,
    ),
    (
        "vvc_vtm_64x64_444_scc.266",
        0x53b1bf6c9a812cd0,
        0xbbd9f03c53fbf1b5,
    ),
    (
        "vvc_vtm_64x64_gbr_act.266",
        0x9de584bd1392b4a0,
        0xad5fe3c0a61d84f3,
    ),
    (
        "vvc_vtm_64x64_lowdelay_p.266",
        0xc91321e5295b1049,
        0xd646dd7853ba41d4,
    ),
    (
        "vvc_vtm_64x64_tb64_b.266",
        0x938ca52a2bc2089a,
        0x3ec5aab3beba21ad,
    ),
    (
        "vvc_vtm_64x64_tb64_p.266",
        0x3869fb0a1375a11c,
        0x112650e3b5d097e8,
    ),
    (
        "vvc_vvenc_128x64_pan_wpp_sao.266",
        0x76fc016872478155,
        0x86ba6fea66532751,
    ),
    (
        "vvc_vvenc_128x64_tiles_wpp.266",
        0xfd73598eacdc582e,
        0x662319a915fb320a,
    ),
    (
        "vvc_vvenc_64x48_static_ra.266",
        0x2b93c1bc6bf03ae1,
        0xaaa3278cf0ead46b,
    ),
    (
        "vvc_vvenc_64x64_cra_rasl.266",
        0x0b5ce296b598d816,
        0x55db5e6b884cf1a2,
    ),
    (
        "vvc_vvenc_64x64_inter_tools.266",
        0x12d42986728ced11,
        0x0e5f0309b7747437,
    ),
    (
        "vvc_vvenc_64x64_lowdelay.266",
        0x941f44ff1a0b6b75,
        0xf64ba0f119fabe45,
    ),
    (
        "vvc_vvenc_64x64_mono8_ctu32_lmcs.266",
        0x10a66ba09ac4ac54,
        0x382cf1a63cf2f1b4,
    ),
    (
        "vvc_vvenc_64x64_pan_slow.266",
        0x747b36a97ba5bda4,
        0x4fcffff245fd8880,
    ),
    (
        "vvc_vvenc_70x38_confwin_hrd_vui_ctu128.266",
        0x4c41257cf60f0a54,
        0x1e2b009e93daad52,
    ),
    (
        "vvc_vvenc_96x64_tiles_wpp_noep.266",
        0xe57e5287b13d7fc4,
        0xf8d9110ad9820d6c,
    ),
];

#[test]
fn every_clip_parses_to_the_recorded_output() {
    let print = std::env::var_os("GOLDEN_PRINT").is_some();
    let mut got = Vec::new();
    for (name, data) in clips() {
        let units = parse_nal_units(&data).unwrap();
        let full = walk(&units);
        assert!(!full.contains("PANIC"), "{name}: {full}");
        // The walk reaches the CTU parser: some CU of every clip is reported.
        assert!(
            full.contains("CodingUnit {"),
            "{name}: no coding unit parsed"
        );
        if let Some(dir) = std::env::var_os("GOLDEN_DUMP") {
            std::fs::write(PathBuf::from(dir).join(format!("{name}.txt")), &full).unwrap();
        }
        let bad = damaged(&data, &units);
        got.push((name, fnv1a(full.as_bytes()), fnv1a(bad.as_bytes())));
    }
    if print {
        for (n, a, b) in &got {
            println!("    (\"{n}\", 0x{a:016x}, 0x{b:016x}),");
        }
        return;
    }
    let want: Vec<(String, u64, u64)> = GOLDEN
        .iter()
        .map(|(n, a, b)| (n.to_string(), *a, *b))
        .collect();
    assert_eq!(got, want);
}
