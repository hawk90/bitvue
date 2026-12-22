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
//! Re-recorded when `CodingUnit` gained `ref_idx_l0` / `ref_idx_l1` (#643): with those two
//! fields removed, the walk text of every clip and of its damaged copies is the previous one
//! byte for byte, and every CU with an index has the MVD of that list.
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
        0xddd3d39c8147b8f8,
        0x698f821d3bb47dff,
    ),
    (
        "vvc_vtm_128x128_ra.266",
        0x25f09200e402d05c,
        0xc61b4c3917dcc20a,
    ),
    (
        "vvc_vtm_128x64_alf_b.266",
        0x08dc3597bd7b4cdb,
        0xe9daaf9ff0f8b99e,
    ),
    (
        "vvc_vtm_128x64_alf_p.266",
        0x98d243ad22903b47,
        0xc501a1e65092d7d6,
    ),
    (
        "vvc_vtm_128x64_mts_zero_out.266",
        0x801b9951fc29ebb9,
        0xf2aa6e236779dee6,
    ),
    (
        "vvc_vtm_128x64_subpics_wpp.266",
        0x0c350a8956543678,
        0x23e2c0942a3c56f8,
    ),
    (
        "vvc_vtm_64x64_422_12bit_rext.266",
        0x528eeecb0f4f259d,
        0x67257475b4e56688,
    ),
    (
        "vvc_vtm_64x64_444_scc.266",
        0x66351364f3f3f61c,
        0x9441b47f8ece98b8,
    ),
    (
        "vvc_vtm_64x64_gbr_act.266",
        0x1a307cb9c619bb9d,
        0xd8d67b580617bb12,
    ),
    (
        "vvc_vtm_64x64_lowdelay_p.266",
        0x68158dc73375bdea,
        0x771ad1f0711e9e03,
    ),
    (
        "vvc_vtm_64x64_tb64_b.266",
        0x49261c31220f8319,
        0x27f606793cbfe989,
    ),
    (
        "vvc_vtm_64x64_tb64_p.266",
        0x2fd80dacaf447a3f,
        0x5076c9d5a268d66c,
    ),
    (
        "vvc_vvenc_128x64_pan_wpp_sao.266",
        0x2b37782152b926ae,
        0x7b47dabc56498f27,
    ),
    (
        "vvc_vvenc_128x64_tiles_wpp.266",
        0x624b317a7e965958,
        0x8efaa76e306f93fd,
    ),
    (
        "vvc_vvenc_64x48_static_ra.266",
        0xf29b549f9266b64b,
        0xd048808c25701bc6,
    ),
    (
        "vvc_vvenc_64x64_cra_rasl.266",
        0xb0d8710ef8147897,
        0xa120ec6c70d0fc75,
    ),
    (
        "vvc_vvenc_64x64_inter_tools.266",
        0x214d651990c60b50,
        0x57fd352efe6d3ac7,
    ),
    (
        "vvc_vvenc_64x64_lowdelay.266",
        0x73ce5a821259b0a7,
        0xcfc97bce52939af6,
    ),
    (
        "vvc_vvenc_64x64_mono8_ctu32_lmcs.266",
        0x1cf9986e76507b76,
        0xeac95a2346682906,
    ),
    (
        "vvc_vvenc_64x64_pan_slow.266",
        0x460087711feeb046,
        0xbc71428e71d47012,
    ),
    (
        "vvc_vvenc_70x38_confwin_hrd_vui_ctu128.266",
        0x6cf730a3240d08da,
        0xe24514d20829df61,
    ),
    (
        "vvc_vvenc_96x64_tiles_wpp_noep.266",
        0xf1f03faa057cc6aa,
        0x9b62ac2f7356e3b3,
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
