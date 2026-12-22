bitvue_test_alloc::install!();

// Frame provenance of the H.266 overlay grids on the clips in test_data (#1133): Verified only
// when every CTU was parsed to its end and every substream ends with its terminating bit, the
// flush's final 1 bit and zero alignment bits at the next entry point or the slice's trailing
// bits. No value is reported for what was not parsed: QP from a parsed coding unit or where the
// spec infers it from the headers (8.7.1, no cu_qp_delta), Intra only on parsed CUs or for I
// slices without IBC / palette (7.4.11.5), no motion vector, no partition block outside the
// parsed CUs.

mod common;

use bitvue_engine::limits::MAX_GRID_DIMENSION;
use bitvue_engine::mv_overlay::{BlockMode, MotionVector as CoreMV};
use bitvue_engine::qp_heatmap::QP_MISSING;
use bitvue_vvc::overlay_extraction::picture_slices;
use bitvue_vvc::slice::{ParameterSets, PictureHeader, SliceHeader};
use bitvue_vvc::*;
use common::hl::{write_pps, write_slice_header};
use common::{annex_b, base_sps, write_sps, W};
use proptest::prelude::*;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn clip(name: &str) -> Vec<u8> {
    let p = if name.starts_with("sample_") {
        root()
            .join("crates/bitvue-decode/tests/fixtures/vvc")
            .join(name)
    } else {
        root().join("test_data").join(name)
    };
    std::fs::read(&p).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// `sh_picture_header_in_slice_header_flag` is the first bit of the slice RBSP.
fn ph_in_sh(u: &NalUnit) -> bool {
    u.payload.first().is_some_and(|b| b & 0x80 != 0)
}

fn starts_picture(units: &[NalUnit], i: usize) -> bool {
    match units[i].nal_type() {
        NalUnitType::PhNut => true,
        t if t.is_vcl() => {
            i == 0 || !matches!(units[i - 1].nal_type(), NalUnitType::PhNut) && ph_in_sh(&units[i])
        }
        _ => false,
    }
}

fn is_param(u: &NalUnit) -> bool {
    matches!(
        u.nal_type(),
        NalUnitType::SpsNut
            | NalUnitType::PpsNut
            | NalUnitType::PrefixApsNut
            | NalUnitType::SuffixApsNut
    )
}

/// Every picture of `name`: the parameter sets received before it, then its own NAL units up to
/// the next picture.
fn pictures(name: &str) -> Vec<Vec<NalUnit>> {
    let units = parse_nal_units(&clip(name)).unwrap();
    let starts: Vec<usize> = (0..units.len())
        .filter(|&i| starts_picture(&units, i))
        .collect();
    starts
        .iter()
        .enumerate()
        .map(|(k, &i)| {
            let end = starts.get(k + 1).copied().unwrap_or(units.len());
            let mut pic: Vec<NalUnit> =
                units[..i].iter().filter(|u| is_param(u)).cloned().collect();
            pic.extend(units[i..end].iter().cloned());
            pic
        })
        .collect()
}

fn none() -> ParameterSets {
    ParameterSets::default()
}

fn census(name: &str) -> (usize, usize, usize) {
    let mut c = (0, 0, 0);
    for pic in pictures(name) {
        match frame_provenance(&pic, &none()) {
            Provenance::Verified => c.0 += 1,
            Provenance::Unverified => c.1 += 1,
            Provenance::Scaffold => c.2 += 1,
        }
    }
    c
}

fn rank(p: Provenance) -> u8 {
    match p {
        Provenance::Scaffold => 0,
        Provenance::Unverified => 1,
        Provenance::Verified => 2,
    }
}

const CLIPS: [&str; 22] = [
    "sample_176x144_9f_10bit.266",
    "vvc_vtm_128x128_ra.266",
    "vvc_vtm_128x64_alf_b.266",
    "vvc_vtm_128x64_alf_p.266",
    "vvc_vtm_128x64_mts_zero_out.266",
    "vvc_vtm_128x64_subpics_wpp.266",
    "vvc_vtm_64x64_422_12bit_rext.266",
    "vvc_vtm_64x64_444_scc.266",
    "vvc_vtm_64x64_gbr_act.266",
    "vvc_vtm_64x64_lowdelay_p.266",
    "vvc_vtm_64x64_tb64_b.266",
    "vvc_vtm_64x64_tb64_p.266",
    "vvc_vvenc_128x64_pan_wpp_sao.266",
    "vvc_vvenc_128x64_tiles_wpp.266",
    "vvc_vvenc_64x48_static_ra.266",
    "vvc_vvenc_64x64_cra_rasl.266",
    "vvc_vvenc_64x64_inter_tools.266",
    "vvc_vvenc_64x64_lowdelay.266",
    "vvc_vvenc_64x64_mono8_ctu32_lmcs.266",
    "vvc_vvenc_64x64_pan_slow.266",
    "vvc_vvenc_70x38_confwin_hrd_vui_ctu128.266",
    "vvc_vvenc_96x64_tiles_wpp_noep.266",
];

fn with_raw(nal: &NalUnit, raw: Vec<u8>) -> NalUnit {
    NalUnit {
        payload: remove_emulation_prevention_bytes(&raw),
        raw_payload: raw,
        ..nal.clone()
    }
}

#[test]
fn real_clips_give_the_expected_provenance() {
    // The CTU walk parses every coding unit of these clips (no palette) to its end, element by
    // element as VTM does (`ctu::vtm_oracle_tests`): every picture is Verified.
    for (name, pictures) in [
        ("sample_176x144_9f_10bit.266", 9),
        ("vvc_vtm_128x128_ra.266", 5),
        ("vvc_vtm_128x64_alf_b.266", 4),
        ("vvc_vtm_128x64_alf_p.266", 4),
        ("vvc_vtm_128x64_mts_zero_out.266", 3),
        ("vvc_vtm_128x64_subpics_wpp.266", 3),
        ("vvc_vtm_64x64_422_12bit_rext.266", 2),
        ("vvc_vtm_64x64_444_scc.266", 3),
        ("vvc_vtm_64x64_gbr_act.266", 3),
        ("vvc_vtm_64x64_lowdelay_p.266", 6),
        ("vvc_vtm_64x64_tb64_b.266", 2),
        ("vvc_vtm_64x64_tb64_p.266", 2),
        ("vvc_vvenc_128x64_pan_wpp_sao.266", 17),
        ("vvc_vvenc_128x64_tiles_wpp.266", 4),
        ("vvc_vvenc_64x48_static_ra.266", 9),
        ("vvc_vvenc_64x64_cra_rasl.266", 34),
        ("vvc_vvenc_64x64_inter_tools.266", 9),
        ("vvc_vvenc_64x64_lowdelay.266", 10),
        ("vvc_vvenc_64x64_mono8_ctu32_lmcs.266", 4),
        ("vvc_vvenc_64x64_pan_slow.266", 9),
        ("vvc_vvenc_70x38_confwin_hrd_vui_ctu128.266", 6),
        ("vvc_vvenc_96x64_tiles_wpp_noep.266", 5),
    ] {
        assert_eq!(census(name), (pictures, 0, 0), "{name}");
    }
}

/// The values of a picture's grids are those the parse or a cited rule gives, nothing else:
/// QP the first luma CU's QpY, `SliceQpY` without cu_qp_delta (8.7.1), a mode only on a parsed CU
/// or in an I slice
/// without IBC / palette (7.4.11.5), no motion vector, one partition block per parsed CU.
fn assert_no_filler(pic: &[NalUnit], what: &str) {
    let ps = none();
    let Some(p) = picture_slices(pic, &ps) else {
        assert!(
            extract_qp_grid(pic, &ps).is_err(),
            "{what}: QP without slices"
        );
        assert!(
            extract_mv_grid(pic, &ps).is_err(),
            "{what}: MV without slices"
        );
        assert!(extract_partition_grid(pic, &ps).is_err(), "{what}: blocks");
        assert_eq!(frame_provenance(pic, &ps), Provenance::Scaffold, "{what}");
        return;
    };
    let o = decode_outcome(pic, &ps).unwrap();
    let ctu = p.sps.ctu_size();
    let qp = extract_qp_grid(pic, &ps).unwrap();
    let mut intra = vec![false; qp.qp.len()];
    let gw = qp.grid_w;
    let mut cus = Vec::new();
    for (nal, sh) in &p.slices {
        for c in p.ctus(nal, sh) {
            let i = (c.y / ctu * gw + c.x / ctu) as usize;
            let q = qp.qp[i];
            if p.pps.pps_cu_qp_delta_enabled_flag {
                // QpY of the CTU's first luma coding unit, parsed to its end.
                let first = c
                    .coding_units
                    .iter()
                    .find(|cu| cu.tree_type != 2)
                    .and_then(|cu| cu.qp_y);
                assert!(
                    q == QP_MISSING && first.is_none() || Some(i32::from(q)) == first,
                    "{what}: QP {q} of CTU {i}"
                );
            } else {
                assert_eq!(q, sh.slice_qp_y as i16, "{what}: inferred QP of CTU {i}");
            }
            intra[i] = c.all_intra;
            cus.extend(c.coding_units);
        }
    }
    if o.is_verified() {
        assert!(
            qp.qp.iter().all(|&q| q != QP_MISSING),
            "{what}: QP of a Verified picture"
        );
    }
    if o.units_decoded == 0 {
        assert!(cus.is_empty(), "{what}: CUs without a decoded CTU");
        if p.pps.pps_cu_qp_delta_enabled_flag {
            assert!(qp.qp.iter().all(|&q| q == QP_MISSING), "{what}: QP");
        }
    }

    let mv = extract_mv_grid(pic, &ps).unwrap();
    assert!(
        mv.mv_l0.iter().chain(&mv.mv_l1).all(|v| v.is_missing()),
        "{what}: MV"
    );
    let modes = mv.mode.unwrap();
    let (bw, bh) = (mv.grid_w, mv.grid_h);
    for by in 0..bh {
        for bx in 0..bw {
            let (x, y) = (bx * 16, by * 16);
            let covered = cus.iter().any(|cu| {
                cu.tree_type != 2
                    && x + 16 > cu.x
                    && x < cu.x + cu.width
                    && y + 16 > cu.y
                    && y < cu.y + cu.height
            }) || intra[(y / ctu * gw + x / ctu) as usize];
            if !covered {
                assert_eq!(
                    modes[(by * bw + bx) as usize],
                    BlockMode::None,
                    "{what}: mode"
                );
            }
        }
    }
    let parts = extract_partition_grid(pic, &ps).unwrap();
    assert_eq!(parts.blocks.len(), cus.len(), "{what}: blocks");
}

#[test]
fn no_value_is_made_up() {
    for name in CLIPS {
        for (i, pic) in pictures(name).iter().enumerate() {
            assert_no_filler(pic, &format!("{name} picture {i}"));
        }
    }
}

fn slice_indices(pic: &[NalUnit]) -> Vec<usize> {
    (0..pic.len())
        .filter(|&k| pic[k].nal_type().is_vcl())
        .collect()
}

/// Error injection on every Verified picture: a slice cut short by one byte, one with the bytes
/// of its back half flipped, one missing, and the picture without slices. None is Verified,
/// none decodes more CTUs, and none carries a filled-in value.
#[test]
fn damaged_pictures_are_not_verified_and_carry_no_filler() {
    let ps = none();
    let mut verified = 0;
    for name in CLIPS {
        for (i, pic) in pictures(name).iter().enumerate() {
            let full = decode_outcome(pic, &ps).unwrap();
            if !full.is_verified() {
                continue;
            }
            verified += 1;
            let what = format!("{name} picture {i}");
            for &s in &slice_indices(pic) {
                let raw = &pic[s].raw_payload;
                let len = raw.len();

                let mut cut = pic.to_vec();
                cut[s] = with_raw(&pic[s], raw[..len - 1].to_vec());
                let o = decode_outcome(&cut, &ps);
                assert!(
                    o.as_ref().map_or(true, |o| !o.is_verified()),
                    "{what}: truncated {s}"
                );
                assert!(o.map_or(0, |o| o.units_decoded) <= full.units_decoded);
                assert_no_filler(&cut, &format!("{what} truncated"));

                let mut bad = pic.to_vec();
                let mut v = raw.clone();
                for b in &mut v[len / 2..] {
                    *b = !*b;
                }
                bad[s] = with_raw(&pic[s], v);
                let o = decode_outcome(&bad, &ps);
                assert!(
                    o.as_ref().map_or(true, |o| !o.is_verified()),
                    "{what}: flipped {s}"
                );
                assert_no_filler(&bad, &format!("{what} flipped"));

                let mut missing = pic.to_vec();
                missing.remove(s);
                let o = decode_outcome(&missing, &ps);
                assert!(
                    o.as_ref().map_or(true, |o| !o.is_verified()),
                    "{what}: without {s}"
                );
                assert_no_filler(&missing, &format!("{what} without slice {s}"));
            }
            let params: Vec<NalUnit> = pic
                .iter()
                .filter(|n| !n.nal_type().is_vcl())
                .cloned()
                .collect();
            assert_eq!(
                frame_provenance(&params, &ps),
                Provenance::Scaffold,
                "{what}"
            );
            assert_no_filler(&params, &format!("{what} without slices"));
        }
    }
    assert!(verified >= 60, "{verified} Verified pictures");
}

/// [`picture_grids`] against what it is one walk of: [`decode_outcome`] /
/// [`frame_provenance`] / [`PictureSlices::outcome`], the luma coding units of
/// [`extract_partition_grid`] in order, the modes of [`extract_mv_grid`] (which also paints the
/// CTUs of an I slice without IBC / palette intra where nothing was parsed), the QpY of
/// [`extract_qp_grid`] at each CTU's first cell, the chroma tree coding units counted, and no
/// value in a cell no coding unit was read for. `false` when the picture has no grids.
fn check_picture_grids(pic: &[NalUnit], ps: &ParameterSets, what: &str) -> bool {
    let Ok(g) = picture_grids(pic, ps) else {
        assert!(decode_outcome(pic, ps).is_err(), "{what}");
        return false;
    };
    let slices = picture_slices(pic, ps).unwrap();
    let ctus: Vec<CodingTreeUnit> = slices
        .slices
        .iter()
        .flat_map(|(n, sh)| slices.ctus(n, sh))
        .collect();
    assert_eq!(g.outcome, decode_outcome(pic, ps).unwrap(), "{what}");
    assert_eq!(g.outcome, slices.outcome(&ctus).unwrap(), "{what}");
    assert_eq!(g.provenance(), frame_provenance(pic, ps), "{what}");
    assert_eq!((g.width, g.height), slices.size(), "{what}");
    assert_eq!(g.ctu_size, slices.sps.ctu_size(), "{what}");
    let cus: Vec<&CodingUnit> = ctus.iter().flat_map(|c| &c.coding_units).collect();
    let chroma = cus.iter().filter(|c| c.tree_type == 2).count();
    assert_eq!(g.chroma_tree_cus, chroma, "{what}");
    let part = extract_partition_grid(pic, ps).unwrap();
    let key = |b: &bitvue_engine::partition_grid::PartitionBlock| {
        (
            b.x,
            b.y,
            b.width,
            b.height,
            b.partition,
            b.depth,
            b.tree_type,
        )
    };
    let luma: Vec<_> = part
        .blocks
        .iter()
        .filter(|b| b.tree_type != Some(2))
        .map(key)
        .collect();
    assert_eq!(part.blocks.len() - luma.len(), chroma, "{what}");
    let got: Vec<_> = g.partition.blocks.iter().map(key).collect();
    assert_eq!(got, luma, "{what}");
    let mv = extract_mv_grid(pic, ps).unwrap();
    assert_eq!((g.mv.grid_w, g.mv.grid_h), (mv.grid_w, mv.grid_h), "{what}");
    let (a, b) = (g.mv.mode.as_ref().unwrap(), mv.mode.as_ref().unwrap());
    for (k, (x, y)) in a.iter().zip(b).enumerate() {
        let all_intra = *x == BlockMode::None && *y == BlockMode::Intra;
        assert!(
            x == y || all_intra,
            "{what}: 16x16 block {k}: {x:?} vs {y:?}"
        );
    }
    // Both grids paint with the same code: every 16x16 block under a luma coding unit (its
    // first and last) has a mode, independently of that code.
    for b in &g.partition.blocks {
        let (x1, y1) = (b.x + b.width - 1, b.y + b.height - 1);
        for (x, y) in [(b.x, b.y), (x1, y1)] {
            let i = (y / 16 * g.mv.grid_w + x / 16) as usize;
            assert_ne!(a[i], BlockMode::None, "{what}: CU at {}x{}", b.x, b.y);
        }
    }
    assert!(g
        .mv
        .mv_l0
        .iter()
        .chain(&g.mv.mv_l1)
        .all(|v| *v == CoreMV::MISSING));
    let qp = extract_qp_grid(pic, ps).unwrap();
    assert_eq!((g.qp.grid_w, g.qp.grid_h), (g.grid_w, g.grid_h), "{what}");
    let per_ctu = g.ctu_size / g.block;
    for cy in 0..qp.grid_h {
        for cx in 0..qp.grid_w {
            let cell = g.qp.qp[(cy * per_ctu * g.grid_w + cx * per_ctu) as usize];
            let want = qp.qp[(cy * qp.grid_w + cx) as usize];
            if cell != QP_MISSING || slices.pps.pps_cu_qp_delta_enabled_flag {
                assert_eq!(cell, want, "{what}: CTU ({cx}, {cy})");
            }
        }
    }
    for (k, m) in g.pred_mode.iter().enumerate() {
        if m.is_none() {
            assert_eq!(
                (g.qp.qp[k], g.ref_idx_l0[k], g.ref_idx_l1[k]),
                (QP_MISSING, None, None),
                "{what}: cell {k}"
            );
        }
    }
    true
}

/// Every picture of every clip, and each with its slices cut to half their length: see
/// [`check_picture_grids`].
#[test]
fn picture_grids_agree_with_the_separate_extractors() {
    let ps = none();
    let mut checked = 0;
    for name in CLIPS {
        for (i, pic) in pictures(name).into_iter().enumerate() {
            let mut cut = pic.clone();
            for s in slice_indices(&pic) {
                let raw = &pic[s].raw_payload;
                cut[s] = with_raw(&pic[s], raw[..raw.len() / 2].to_vec());
            }
            checked += usize::from(check_picture_grids(&pic, &ps, &format!("{name} #{i}")));
            checked += usize::from(check_picture_grids(&cut, &ps, &format!("{name} #{i} cut")));
        }
    }
    assert!(checked >= 200, "{checked} pictures with grids");
}

/// [`pred_mode_code`]: the numbering [`PictureGrids::pred_mode`] documents.
#[test]
fn pred_mode_codes() {
    let modes = [
        PredMode::Intra,
        PredMode::Inter,
        PredMode::Skip,
        PredMode::Ibc,
        PredMode::Palette,
    ];
    let codes: Vec<u8> = modes.iter().map(|m| pred_mode_code(*m)).collect();
    assert_eq!(codes, [0, 1, 2, 3, 4]);
}

/// A single-slice IDR picture of `w`x`h` luma samples (CTU `32 << ctu_minus5`, MinCbSizeY 4,
/// picture header in the slice header) whose slice data is one byte of garbage and the
/// trailing bits.
fn synthetic_picture(ctu_minus5: u8, w: u32, h: u32) -> Vec<NalUnit> {
    let mut sps = base_sps();
    sps.sps_log2_ctu_size_minus5 = ctu_minus5;
    sps.sps_pic_width_max_in_luma_samples = w;
    sps.sps_pic_height_max_in_luma_samples = h;
    let pps = bitvue_vvc::Pps {
        pps_pic_width_in_luma_samples: w,
        pps_pic_height_in_luma_samples: h,
        ..bitvue_vvc::Pps::default()
    };
    let sh = SliceHeader {
        sh_picture_header_in_slice_header_flag: true,
        picture_header: Some(PictureHeader {
            ph_gdr_or_irap_pic_flag: true,
            ph_intra_slice_allowed_flag: true,
            ph_pic_output_flag: true,
            ..PictureHeader::default()
        }),
        ..SliceHeader::default()
    };
    let mut nals = Vec::new();
    let mut wr = W::new();
    write_sps(&mut wr, &sps);
    nals.push(wr.bytes());
    let mut wr = W::new();
    write_pps(&mut wr, &pps);
    nals.push(wr.bytes());
    let mut wr = W::new();
    let idr = NalUnitType::IdrNLp as u8;
    wr.nal_header(idr, 1);
    write_slice_header(&mut wr, idr, &sps, &pps, None, &sh, 1, 1);
    wr.u("slice_data", 8, 0xa5);
    wr.u("slice_data", 8, 0x80);
    nals.push(wr.bytes());
    parse_nal_units(&annex_b(&nals)).unwrap()
}

/// [`picture_grids`]' cell is MinCbSizeY doubled while the grid passes the allocation limits
/// (512 cells a row or column): 4096 / 8 and 8192 / 16 are the most. Past the limits at
/// CtbSizeY (more than 512 CTB columns or rows) no grid is made and the picture is Scaffold.
#[test]
fn grid_cells_double_up_to_the_allocation_limit() {
    let ps = none();
    for (w, h, block, (gw, gh)) in [
        (2048, 64, 4, (512, 16)),
        // Exactly MAX_GRID_BLOCKS cells.
        (2048, 2048, 4, (512, 512)),
        // 4 gives 750 columns, 8 gives 375 (a step of 6 would fit already).
        (3000, 64, 8, (375, 8)),
        (4096, 64, 8, (512, 8)),
        (8192, 4352, 16, (512, 272)),
        (64, 8192, 16, (4, 512)),
    ] {
        let pic = synthetic_picture(1, w, h);
        let g = picture_grids(&pic, &ps).unwrap_or_else(|e| panic!("{w}x{h}: {e}"));
        assert_eq!((g.block, g.grid_w, g.grid_h), (block, gw, gh), "{w}x{h}");
        assert_eq!(g.qp.qp.len(), (gw * gh) as usize);
        assert_eq!(g.pred_mode.len(), (gw * gh) as usize);
        check_picture_grids(&pic, &ps, &format!("{w}x{h}"));
    }
    let max = 32 * MAX_GRID_DIMENSION;
    for (w, h) in [(max, 64), (64, max), (max + 8, 64), (64, max + 8)] {
        let pic = synthetic_picture(0, w, h);
        let fits = w <= max && h <= max;
        assert_eq!(decode_outcome(&pic, &ps).is_ok(), fits, "{w}x{h}");
        assert_eq!(extract_qp_grid(&pic, &ps).is_ok(), fits, "{w}x{h}");
        assert_eq!(extract_partition_grid(&pic, &ps).is_ok(), fits, "{w}x{h}");
        if !fits {
            assert_eq!(frame_provenance(&pic, &ps), Provenance::Scaffold);
            let e = decode_outcome(&pic, &ps).unwrap_err().to_string();
            assert!(e.contains("exceed maximum 512"), "{e}");
        }
    }
}

/// Wider or taller than 8192: the cells would double to 32 and fit, but the 16x16 mode grid
/// does not (more than 512 blocks a row or column), so there are no grids and no MV grid at
/// all, while the outcome in CTUs is there.
#[test]
fn no_grids_past_8192_as_read_today() {
    let ps = none();
    for (w, h) in [(8256, 64), (64, 8256), (16384, 64)] {
        let pic = synthetic_picture(1, w, h);
        assert!(decode_outcome(&pic, &ps).is_ok(), "{w}x{h}");
        assert!(extract_qp_grid(&pic, &ps).is_ok(), "{w}x{h}");
        let e = picture_grids(&pic, &ps).unwrap_err().to_string();
        assert!(e.contains("exceed maximum 512"), "{w}x{h}: {e}");
        assert!(extract_mv_grid(&pic, &ps).is_err(), "{w}x{h}");
    }
}

/// The Verified pictures of the clips, for the property tests.
fn verified_pictures() -> Vec<Vec<NalUnit>> {
    let ps = none();
    CLIPS
        .iter()
        .flat_map(|n| pictures(n))
        .filter(|p| decode_outcome(p, &ps).unwrap().is_verified())
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Monotonicity: cutting a slice of a Verified picture shorter never raises the provenance
    /// nor decodes more CTUs.
    #[test]
    fn damaging_more_never_raises_provenance(
        pick in any::<prop::sample::Index>(),
        slice in any::<prop::sample::Index>(),
        a in 0.0f64..1.0,
        b in 0.0f64..1.0,
    ) {
        let ps = none();
        let pics = verified_pictures();
        let pic = &pics[pick.index(pics.len())];
        let slices = slice_indices(pic);
        let s = slices[slice.index(slices.len())];
        let raw = &pic[s].raw_payload;
        let (short, long) = if a < b { (a, b) } else { (b, a) };
        let cut = |f: f64| {
            let mut p = pic.clone();
            p[s] = with_raw(&pic[s], raw[..(raw.len() as f64 * f) as usize].to_vec());
            p
        };
        let score = |p: &[NalUnit]| {
            decode_outcome(p, &ps).map_or((0, 0), |o| (rank(o.provenance()), o.units_decoded))
        };
        let full = score(pic);
        let (l, sh) = (score(&cut(long)), score(&cut(short)));
        prop_assert!(sh.0 <= l.0 && l.0 <= full.0, "{sh:?} {l:?} {full:?}");
        prop_assert!(sh.1 <= l.1 && l.1 <= full.1, "{sh:?} {l:?} {full:?}");
    }
}
