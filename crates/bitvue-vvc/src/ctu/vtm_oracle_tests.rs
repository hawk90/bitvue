//! The CTU walk against the H.266 reference decoder (VTM 24.0), element by element (#1137,
//! #992, #994, #996, #997): for every CTU and coding unit of the clips below, the arithmetic
//! decoder's position and state where it starts, every syntax element it parses (SAO, ALF,
//! splits, prediction syntax, transform units, coded block flags, QP deltas, transform skip,
//! LFNST and MTS indices), the coefficient levels of every residual block and the QpY of every
//! coding unit (8.7.1) must be VTM's.
//!
//! Fixtures `tests/fixtures/<clip>.vtm` come from `scripts/vvc_vtm_trace_fixture.py` (format in
//! its docstring; commands in `test_data/README.md`). A fixture may hold a subset of the
//! clip's pictures (`# pictures` lists their POCs); then only those are compared.
//!
//! A coding unit this parser does not parse (palette coding) stops its substream: the
//! trace up to its prediction mode must match, the rest of the substream is not compared
//! and the clip's count of such CTUs is pinned.
//!
//! The walk's contexts used across all clips are recorded; `UNEXERCISED` pins those no clip
//! reaches, with the reason. `BITVUE_VTM_COVER=1` prints a greedy set cover of the clips
//! over the contexts used (which clips are needed to keep the coverage).

use super::{ParsedCtu, Stop};
use crate::cabac_tables as ct;
use crate::nal::{parse_nal_units, NalUnit, NalUnitType};
use crate::overlay_extraction::{picture_slices, trace_slice};
use crate::slice::ParameterSets;
use std::collections::{BTreeMap, BTreeSet};

/// A clip, its fixture name, and the CTUs whose substream stops at palette coding.
struct Clip {
    name: &'static str,
    data: &'static [u8],
    palette_stops: usize,
}

macro_rules! clip {
    ($name:literal, $path:literal, $stops:expr) => {
        Clip {
            name: $name,
            data: include_bytes!($path),
            palette_stops: $stops,
        }
    };
}

const CLIPS: &[Clip] = &[
    clip!(
        "vvc_vvenc_64x64_pan_slow",
        "../../../../test_data/vvc_vvenc_64x64_pan_slow.266",
        0
    ),
    clip!(
        "vvc_vvenc_128x64_pan_wpp_sao",
        "../../../../test_data/vvc_vvenc_128x64_pan_wpp_sao.266",
        0
    ),
    clip!(
        "vvc_vvenc_128x64_tiles_wpp",
        "../../../../test_data/vvc_vvenc_128x64_tiles_wpp.266",
        0
    ),
    clip!(
        "vvc_vvenc_64x48_static_ra",
        "../../../../test_data/vvc_vvenc_64x48_static_ra.266",
        0
    ),
    clip!(
        "vvc_vvenc_64x64_cra_rasl",
        "../../../../test_data/vvc_vvenc_64x64_cra_rasl.266",
        0
    ),
    clip!(
        "vvc_vvenc_64x64_lowdelay",
        "../../../../test_data/vvc_vvenc_64x64_lowdelay.266",
        0
    ),
    clip!(
        "vvc_vvenc_64x64_mono8_ctu32_lmcs",
        "../../../../test_data/vvc_vvenc_64x64_mono8_ctu32_lmcs.266",
        0
    ),
    clip!(
        "vvc_vvenc_70x38_confwin_hrd_vui_ctu128",
        "../../../../test_data/vvc_vvenc_70x38_confwin_hrd_vui_ctu128.266",
        0
    ),
    clip!(
        "vvc_vvenc_96x64_tiles_wpp_noep",
        "../../../../test_data/vvc_vvenc_96x64_tiles_wpp_noep.266",
        0
    ),
    clip!(
        "vvc_vvenc_64x64_inter_tools",
        "../../../../test_data/vvc_vvenc_64x64_inter_tools.266",
        0
    ),
    clip!(
        "vvc_vtm_64x64_lowdelay_p",
        "../../../../test_data/vvc_vtm_64x64_lowdelay_p.266",
        0
    ),
    clip!(
        "vvc_vtm_64x64_444_scc",
        "../../../../test_data/vvc_vtm_64x64_444_scc.266",
        0
    ),
    clip!(
        "vvc_vtm_64x64_gbr_act",
        "../../../../test_data/vvc_vtm_64x64_gbr_act.266",
        0
    ),
    clip!(
        "vvc_vtm_64x64_422_12bit_rext",
        "../../../../test_data/vvc_vtm_64x64_422_12bit_rext.266",
        0
    ),
    clip!(
        "vvc_vtm_128x64_subpics_wpp",
        "../../../../test_data/vvc_vtm_128x64_subpics_wpp.266",
        0
    ),
    clip!(
        "vvc_vtm_64x64_tb64_p",
        "../../../../test_data/vvc_vtm_64x64_tb64_p.266",
        0
    ),
    clip!(
        "vvc_vtm_64x64_tb64_b",
        "../../../../test_data/vvc_vtm_64x64_tb64_b.266",
        0
    ),
    clip!(
        "vvc_vtm_128x128_ra",
        "../../../../test_data/vvc_vtm_128x128_ra.266",
        0
    ),
    clip!(
        "vvc_vtm_128x64_mts_zero_out",
        "../../../../test_data/vvc_vtm_128x64_mts_zero_out.266",
        0
    ),
    clip!(
        "vvc_vtm_128x64_alf_p",
        "../../../../test_data/vvc_vtm_128x64_alf_p.266",
        0
    ),
    clip!(
        "vvc_vtm_128x64_alf_b",
        "../../../../test_data/vvc_vtm_128x64_alf_b.266",
        0
    ),
    clip!(
        "sample_176x144_9f_10bit",
        "../../../../crates/bitvue-decode/tests/fixtures/vvc/sample_176x144_9f_10bit.266",
        0
    ),
];

/// Inter prediction syntax cannot occur in I slices (initType 0).
const I: &str = "inter syntax in an I slice";
/// An IBC CU's `amvr_precision_idx` has one bin, ctxInc 1 (`amvr_flag` is not coded).
const IBC_AMVR: &str = "only ctxInc 1 of amvr_precision_idx in I slices (IBC)";
/// The walk stops at palette coding (#993), and no clip has palette CUs.
const PALETTE: &str = "palette coding is not parsed and no clip has it";
/// VTM 24.0's encoder fails with palette enabled (CodingStructure::addCU check), vvenc
/// has no palette mode: no clip has `sps_palette_enabled_flag`.
const PLT_CLIP: &str = "no clip enables palette";
/// The encoders chose no CC-ALF for Cr, no CC-ALF for Cb in P/B slices and no more
/// than one chroma ALF alternative on the clips.
const ALF: &str = "CC-ALF / chroma ALF alternatives not chosen by the encoders";
/// Reachable; the clips' encoders did not produce the neighbourhood, block size or
/// combination (initType 1 is a P slice or a B slice with sh_cabac_init_flag).
const RARE: &str = "reachable, not produced on the clips";

/// Contexts no clip uses (`element ctxInc initType t`), with the reason.
const UNEXERCISED: &[(&str, &str)] = &[
    ("alf_ctb_cc_cr_idc 0 initType 0", ALF),
    ("alf_ctb_cc_cr_idc 1 initType 0", ALF),
    ("alf_ctb_cc_cr_idc 2 initType 0", ALF),
    ("alf_ctb_filter_alt_idx 0 initType 0", ALF),
    ("alf_ctb_filter_alt_idx 1 initType 0", ALF),
    ("non_inter_flag 0 initType 0", I),
    ("non_inter_flag 1 initType 0", I),
    ("cu_skip_flag 2 initType 0", RARE),
    ("pred_mode_flag 0 initType 0", I),
    ("pred_mode_flag 1 initType 0", I),
    ("pred_mode_plt_flag 0 initType 0", PLT_CLIP),
    ("inter_pred_idc 0 initType 0", I),
    ("inter_pred_idc 1 initType 0", I),
    ("inter_pred_idc 2 initType 0", I),
    ("inter_pred_idc 3 initType 0", I),
    ("inter_pred_idc 4 initType 0", I),
    ("inter_pred_idc 5 initType 0", I),
    ("inter_affine_flag 0 initType 0", I),
    ("inter_affine_flag 1 initType 0", I),
    ("inter_affine_flag 2 initType 0", I),
    ("cu_affine_type_flag 0 initType 0", I),
    ("sym_mvd_flag 0 initType 0", I),
    ("ref_idx 0 initType 0", I),
    ("ref_idx 1 initType 0", I),
    ("amvr_flag 0 initType 0", I),
    ("amvr_flag 1 initType 0", I),
    ("amvr_precision_idx 0 initType 0", IBC_AMVR),
    ("amvr_precision_idx 2 initType 0", IBC_AMVR),
    ("bcw_idx 0 initType 0", I),
    ("regular_merge_flag 0 initType 0", I),
    ("regular_merge_flag 1 initType 0", I),
    ("mmvd_merge_flag 0 initType 0", I),
    ("mmvd_cand_flag 0 initType 0", I),
    ("mmvd_distance_idx 0 initType 0", I),
    ("ciip_flag 0 initType 0", I),
    ("merge_subblock_flag 0 initType 0", I),
    ("merge_subblock_flag 1 initType 0", I),
    ("merge_subblock_flag 2 initType 0", I),
    ("merge_subblock_idx 0 initType 0", I),
    ("palette_transpose_flag 0 initType 0", PALETTE),
    ("copy_above_palette_indices_flag 0 initType 0", PALETTE),
    ("run_copy_flag 0 initType 0", PALETTE),
    ("run_copy_flag 1 initType 0", PALETTE),
    ("run_copy_flag 2 initType 0", PALETTE),
    ("run_copy_flag 3 initType 0", PALETTE),
    ("run_copy_flag 4 initType 0", PALETTE),
    ("run_copy_flag 5 initType 0", PALETTE),
    ("run_copy_flag 6 initType 0", PALETTE),
    ("run_copy_flag 7 initType 0", PALETTE),
    ("cu_sbt_flag 0 initType 0", I),
    ("cu_sbt_flag 1 initType 0", I),
    ("cu_sbt_quad_flag 0 initType 0", I),
    ("cu_sbt_horizontal_flag 0 initType 0", I),
    ("cu_sbt_horizontal_flag 1 initType 0", I),
    ("cu_sbt_horizontal_flag 2 initType 0", I),
    ("cu_sbt_pos_flag 0 initType 0", I),
    ("mts_idx 3 initType 0", RARE),
    ("last_sig_coeff_y_prefix 13 initType 0", RARE),
    ("last_sig_coeff_y_prefix 14 initType 0", RARE),
    ("alf_ctb_cc_cb_idc 1 initType 1", ALF),
    ("alf_ctb_cc_cb_idc 2 initType 1", ALF),
    ("alf_ctb_cc_cr_idc 0 initType 1", ALF),
    ("alf_ctb_cc_cr_idc 1 initType 1", ALF),
    ("alf_ctb_cc_cr_idc 2 initType 1", ALF),
    ("alf_ctb_filter_alt_idx 0 initType 1", ALF),
    ("alf_ctb_filter_alt_idx 1 initType 1", ALF),
    ("split_qt_flag 2 initType 1", RARE),
    ("pred_mode_ibc_flag 2 initType 1", RARE),
    ("pred_mode_plt_flag 0 initType 1", PLT_CLIP),
    ("inter_pred_idc 0 initType 1", RARE),
    ("inter_pred_idc 1 initType 1", RARE),
    ("bcw_idx 0 initType 1", RARE),
    ("intra_mip_flag 1 initType 1", RARE),
    ("intra_mip_flag 2 initType 1", RARE),
    ("intra_subpartitions_split_flag 0 initType 1", RARE),
    ("intra_luma_not_planar_flag 0 initType 1", RARE),
    ("palette_transpose_flag 0 initType 1", PALETTE),
    ("copy_above_palette_indices_flag 0 initType 1", PALETTE),
    ("run_copy_flag 0 initType 1", PALETTE),
    ("run_copy_flag 1 initType 1", PALETTE),
    ("run_copy_flag 2 initType 1", PALETTE),
    ("run_copy_flag 3 initType 1", PALETTE),
    ("run_copy_flag 4 initType 1", PALETTE),
    ("run_copy_flag 5 initType 1", PALETTE),
    ("run_copy_flag 6 initType 1", PALETTE),
    ("run_copy_flag 7 initType 1", PALETTE),
    ("lfnst_idx 0 initType 1", RARE),
    ("lfnst_idx 1 initType 1", RARE),
    ("lfnst_idx 2 initType 1", RARE),
    ("mts_idx 3 initType 1", RARE),
    ("tu_y_coded_flag 2 initType 1", RARE),
    ("tu_y_coded_flag 3 initType 1", RARE),
    ("last_sig_coeff_y_prefix 13 initType 1", RARE),
    ("last_sig_coeff_y_prefix 14 initType 1", RARE),
    ("sb_coded_flag 6 initType 1", RARE),
    ("par_level_flag 29 initType 1", RARE),
    ("abs_level_gtx_flag 29 initType 1", RARE),
    ("abs_level_gtx_flag 61 initType 1", RARE),
    ("coeff_sign_flag 5 initType 1", RARE),
    ("alf_ctb_cc_cb_idc 0 initType 2", ALF),
    ("alf_ctb_cc_cb_idc 1 initType 2", ALF),
    ("alf_ctb_cc_cb_idc 2 initType 2", ALF),
    ("alf_ctb_cc_cr_idc 0 initType 2", ALF),
    ("alf_ctb_cc_cr_idc 1 initType 2", ALF),
    ("alf_ctb_cc_cr_idc 2 initType 2", ALF),
    ("alf_ctb_filter_alt_idx 0 initType 2", ALF),
    ("alf_ctb_filter_alt_idx 1 initType 2", ALF),
    ("pred_mode_ibc_flag 2 initType 2", RARE),
    ("pred_mode_plt_flag 0 initType 2", PLT_CLIP),
    ("amvr_flag 1 initType 2", RARE),
    ("amvr_precision_idx 2 initType 2", RARE),
    ("intra_mip_flag 2 initType 2", RARE),
    ("palette_transpose_flag 0 initType 2", PALETTE),
    ("copy_above_palette_indices_flag 0 initType 2", PALETTE),
    ("run_copy_flag 0 initType 2", PALETTE),
    ("run_copy_flag 1 initType 2", PALETTE),
    ("run_copy_flag 2 initType 2", PALETTE),
    ("run_copy_flag 3 initType 2", PALETTE),
    ("run_copy_flag 4 initType 2", PALETTE),
    ("run_copy_flag 5 initType 2", PALETTE),
    ("run_copy_flag 6 initType 2", PALETTE),
    ("run_copy_flag 7 initType 2", PALETTE),
    ("lfnst_idx 1 initType 2", RARE),
    ("tu_y_coded_flag 3 initType 2", RARE),
    ("par_level_flag 15 initType 2", RARE),
    ("abs_level_gtx_flag 15 initType 2", RARE),
    ("abs_level_gtx_flag 47 initType 2", RARE),
    ("abs_level_gtx_flag 69 initType 2", RARE),
    ("abs_level_gtx_flag 70 initType 2", RARE),
    ("abs_level_gtx_flag 71 initType 2", RARE),
];

/// A fixture: the POCs it covers (all when `None`) and its lines, comments dropped.
struct Fixture {
    pictures: Option<BTreeSet<u32>>,
    lines: Vec<String>,
}

fn read_fixture(name: &str) -> Fixture {
    let path = format!("{}/tests/fixtures/{name}.vtm", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let mut pictures = None;
    let mut lines = Vec::new();
    for l in text.lines() {
        if let Some(p) = l.strip_prefix("# pictures ") {
            pictures = Some(p.split(',').map(|v| v.trim().parse().unwrap()).collect());
        } else if let Some(s) = l.strip_prefix("# stopped") {
            panic!("{name}: VTM stopped decoding ({s})");
        } else if !l.starts_with('#') && !l.is_empty() {
            lines.push(l.to_string());
        }
    }
    Fixture { pictures, lines }
}

/// The slices of a stream with the walk's trace of each: `(poc, first CTB, CTUs, trace)`.
type TracedSlice = (u32, u32, Vec<ParsedCtu>, super::SliceTrace);

fn trace_stream(data: &[u8]) -> Vec<TracedSlice> {
    let units = parse_nal_units(data).unwrap();
    let ps = ParameterSets::default();
    let mut out = Vec::new();
    let mut i = 0;
    while i < units.len() {
        let starts_picture = match units[i].nal_type() {
            NalUnitType::PhNut => true,
            t if t.is_vcl() => {
                i == 0
                    || !matches!(units[i - 1].nal_type(), NalUnitType::PhNut)
                        && units[i].payload.first().is_some_and(|b| b & 0x80 != 0)
            }
            _ => false,
        };
        if starts_picture {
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
            if let Some(pic) = picture_slices(&window, &ps) {
                for (nal, sh) in &pic.slices {
                    let poc = sh
                        .picture_header(pic.ph.as_ref())
                        .map(|h| h.ph_pic_order_cnt_lsb)
                        .unwrap();
                    let first = sh.ctb_addrs().first().copied().unwrap_or(0);
                    let (ctus, trace) = trace_slice(nal, sh, &pic).expect("slice parsed");
                    out.push((poc, first, ctus, trace));
                }
            }
        }
        i += 1;
    }
    out
}

/// A `T` block: the CTU line and the CU lines after it.
fn blocks(lines: &[&str]) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = Vec::new();
    for l in lines {
        if l.starts_with("T ") {
            out.push(vec![l.to_string()]);
        } else if let Some(b) = out.last_mut() {
            b.push(l.to_string());
        }
    }
    out
}

/// The first difference of two traces of a CTU, naming the line (CTU or CU) and element.
fn first_difference(want: &[String], got: &[String], prefix_ok: bool) -> Option<String> {
    for (k, w) in want.iter().enumerate() {
        let Some(g) = got.get(k) else {
            if prefix_ok {
                return None;
            }
            return Some(format!("missing line: VTM `{w}`"));
        };
        let wt: Vec<&str> = w.split(' ').collect();
        let gt: Vec<&str> = g.split(' ').collect();
        let head = wt.iter().take_while(|t| !t.starts_with('@')).count();
        for (j, t) in wt.iter().enumerate() {
            match gt.get(j) {
                Some(u) if u == t => {}
                Some(u) => {
                    let what = if j < head || t.starts_with('@') {
                        "position".to_string()
                    } else {
                        format!("element {}", t.split('=').next().unwrap())
                    };
                    return Some(format!(
                        "{} {what}: VTM `{t}`, walk `{u}`\n  VTM  {w}\n  walk {g}",
                        wt[..head].join(" ")
                    ));
                }
                None if prefix_ok && k + 1 == got.len() => return None,
                None => {
                    return Some(format!(
                        "{}: walk ends before VTM `{t}`\n  VTM  {w}\n  walk {g}",
                        wt[..head].join(" ")
                    ))
                }
            }
        }
        if gt.len() > wt.len() {
            return Some(format!(
                "{}: walk has more: `{}`\n  VTM  {w}\n  walk {g}",
                wt[..head].join(" "),
                gt[wt.len()]
            ));
        }
    }
    (got.len() > want.len()).then(|| format!("extra line: walk `{}`", got[want.len()]))
}

/// Compares a clip; returns the contexts it used and its CTU count.
fn check_clip(c: &Clip, failures: &mut Vec<String>) -> (Vec<bool>, usize) {
    let fx = read_fixture(c.name);
    // VTM's lines by (poc, first CTB of the slice).
    let mut vtm: BTreeMap<(u32, u32), Vec<&str>> = BTreeMap::new();
    let mut cur = None;
    for l in &fx.lines {
        if let Some(s) = l.strip_prefix("S ") {
            let v: Vec<u32> = s.split(' ').map(|t| t.parse().unwrap()).collect();
            cur = Some((v[0], v[1]));
            vtm.entry((v[0], v[1])).or_default();
        } else if let Some(k) = cur {
            vtm.get_mut(&k).unwrap().push(l);
        }
    }
    let mut used = vec![false; 3 * ct::NUM_CTX];
    let mut seen = BTreeSet::new();
    let mut n_ctu = 0;
    let mut palette = 0;
    for (poc, first, ctus, trace) in trace_stream(c.data) {
        if fx.pictures.as_ref().is_some_and(|p| !p.contains(&poc)) {
            continue;
        }
        let key = (poc, first);
        seen.insert(key);
        let Some(want) = vtm.get(&key) else {
            failures.push(format!(
                "{}: slice POC {poc} CTB {first} not in the fixture",
                c.name
            ));
            continue;
        };
        for (i, v) in trace.used.iter().enumerate() {
            used[trace.init_type * ct::NUM_CTX + i] |= v;
        }
        let got_lines: Vec<&str> = trace.text.lines().filter(|l| !l.is_empty()).collect();
        let want_b = blocks(want);
        let got_b = blocks(&got_lines);
        let by_addr = |b: &Vec<Vec<String>>| -> BTreeMap<u32, Vec<String>> {
            b.iter()
                .map(|l| (l[0].split(' ').nth(1).unwrap().parse().unwrap(), l.clone()))
                .collect()
        };
        let (want_m, got_m) = (by_addr(&want_b), by_addr(&got_b));
        let mut palette_seen = false;
        for p in &ctus {
            n_ctu += 1;
            let w = &want_m[&p.addr];
            let palette_stop = p.stop == Some(Stop::Unsupported("palette coding"));
            palette += usize::from(palette_stop);
            let got = got_m.get(&p.addr);
            let diff = match got {
                Some(g) => first_difference(w, g, palette_stop),
                // Only a CTU after a palette stop in its substream goes unparsed.
                None if palette_seen => None,
                None => Some(format!("CTU {}: not parsed", p.addr)),
            };
            palette_seen |= palette_stop;
            let diff = diff.or_else(|| {
                // A stop other than palette coding is a failure even where the trace matched.
                p.stop
                    .filter(|_| !palette_stop)
                    .map(|s| format!("CTU {}: walk stopped: {}", p.addr, s.reason()))
            });
            if let Some(d) = diff {
                failures.push(format!("{}: POC {poc} slice CTB {first}: {d}", c.name));
                return (used, n_ctu);
            }
        }
    }
    if let Some(missing) = vtm
        .keys()
        .find(|k| !seen.contains(k) && fx.pictures.as_ref().is_none_or(|p| p.contains(&k.0)))
    {
        failures.push(format!("{}: VTM slice {missing:?} not parsed", c.name));
    }
    if palette != c.palette_stops {
        failures.push(format!(
            "{}: {palette} CTUs stop at palette coding, expected {}",
            c.name, c.palette_stops
        ));
    }
    (used, n_ctu)
}

/// `(element, ctxInc)` of context `i`.
fn context_name(i: usize) -> (&'static str, usize) {
    ct::ELEMENTS
        .iter()
        .rev()
        .find(|(_, off, _)| *off <= i)
        .map(|(n, off, _)| (*n, i - off))
        .unwrap()
}

#[test]
fn clips_match_vtm_element_by_element() {
    let mut failures = Vec::new();
    let mut all = vec![false; 3 * ct::NUM_CTX];
    let mut per_clip = Vec::new();
    for c in CLIPS {
        let (used, n) = check_clip(c, &mut failures);
        eprintln!(
            "{}: {n} CTUs, {} contexts",
            c.name,
            used.iter().filter(|u| **u).count()
        );
        for (a, u) in all.iter_mut().zip(&used) {
            *a |= u;
        }
        per_clip.push((c.name, used));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    let unused: Vec<String> = (0..3 * ct::NUM_CTX)
        .filter(|&i| !all[i])
        .map(|i| {
            let (n, k) = context_name(i % ct::NUM_CTX);
            format!("{n} {k} initType {}", i / ct::NUM_CTX)
        })
        .collect();
    let pinned: Vec<String> = UNEXERCISED.iter().map(|(e, _)| e.to_string()).collect();
    eprintln!(
        "contexts used: {} of {}",
        3 * ct::NUM_CTX - unused.len(),
        3 * ct::NUM_CTX
    );
    if std::env::var_os("BITVUE_VTM_COVER").is_some() {
        let mut left: BTreeSet<usize> = (0..3 * ct::NUM_CTX).filter(|&i| all[i]).collect();
        while !left.is_empty() {
            let (name, used) = per_clip
                .iter()
                .max_by_key(|(_, u)| left.iter().filter(|&&i| u[i]).count())
                .unwrap();
            let gain = left.iter().filter(|&&i| used[i]).count();
            eprintln!("cover: {name} +{gain}");
            left.retain(|&i| !used[i]);
        }
    }
    assert_eq!(unused, pinned, "contexts no clip uses (UNEXERCISED)");
}
