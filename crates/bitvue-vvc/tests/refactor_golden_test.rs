//! Golden digests of the whole parser output on every H.266 clip, recorded before the long
//! parse functions were split (#648): SPS/PPS (with `check_with_sps`), APS, picture headers,
//! slice headers, the CTUs of every picture, the QP/MV/partition grids and the decode outcome,
//! as `Debug` text.
//! The same walk runs on damaged copies of each clip (each NAL unit truncated or with a bit
//! flipped, the byte stream cut short), so error paths are pinned too.
//!
//! To re-record after an intentional output change, run with `GOLDEN_PRINT=1`.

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
        0x258e1f129270a497,
        0xcd6afc98ec2393d3,
    ),
    (
        "vvc_vvenc_128x64_pan_wpp_sao.266",
        0x32c228feb37448b9,
        0x11cf45ca6fd295bb,
    ),
    (
        "vvc_vvenc_128x64_tiles_wpp.266",
        0x2a37a74f7153d405,
        0x9f1d33e793107b91,
    ),
    (
        "vvc_vvenc_64x48_static_ra.266",
        0xba25ecbc5a671f4d,
        0x71d59eab4f5c0ffe,
    ),
    (
        "vvc_vvenc_64x64_cra_rasl.266",
        0xb21a299ceed3271c,
        0x260a5286e3dc8925,
    ),
    (
        "vvc_vvenc_64x64_lowdelay.266",
        0xf0d27bab0de61c0a,
        0x20bed092d38d47b6,
    ),
    (
        "vvc_vvenc_64x64_mono8_ctu32_lmcs.266",
        0xa65b8276ae14680f,
        0x38238663715bcdf9,
    ),
    (
        "vvc_vvenc_64x64_pan_slow.266",
        0xc1230ae0ebff1ad7,
        0xb578d0c1a358432b,
    ),
    (
        "vvc_vvenc_70x38_confwin_hrd_vui_ctu128.266",
        0x51b91bd0c50ded68,
        0xe1f740799941df95,
    ),
    (
        "vvc_vvenc_96x64_tiles_wpp_noep.266",
        0xcb782b9514c7dc07,
        0x412bfbd49c64691d,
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
