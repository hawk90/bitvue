//! The default CDF tables against the AV1 specification, through the accessors (#785).
//!
//! `cdf_defaults_oracle.txt` is the output of `scripts/av1_cdf_oracle.py`, which reads the spec's
//! `Default_*_Cdf` tables (section 10) and maps every accessor call to its spec table and index on
//! its own, without this crate. It holds one digest per accessor and qindex bucket, over the rows
//! `<call> <v> <v> ...` that accessor hands out. Here the same rows come from
//! `CdfContext::new_with_qcat`. On a mismatch, compare the rows this test prints with
//! `scripts/av1_cdf_oracle.py .refs/av1-spec --rows <accessor>`.
//!
//! The other tests cover what selects a CDF and what happens to it later: every call reaches its
//! own storage, out-of-range arguments land on the last slot, every default survives adaptation,
//! and the end-of-frame save takes each CDF from the right place (dav1d's
//! `dav1d_cdf_thread_update` grouping, transcribed below).

use std::collections::{BTreeMap, BTreeSet};

use bitvue_av1_codec::{update_cdf, BlockSize, CdfContext};
use proptest::prelude::*;

type Get = Box<dyn for<'a> Fn(&'a mut CdfContext) -> &'a mut [u16]>;

/// One accessor call: the accessor's short name, the call as the oracle spells it, the call, and
/// which CDF it is meant to reach (the call itself, but calls that share a CDF on purpose share
/// this).
struct Row {
    name: &'static str,
    call: String,
    get: Get,
    slot: String,
}

fn row(name: &'static str, args: String, get: Get) -> Row {
    let call = format!("{name}({args})");
    Row {
        name,
        slot: call.clone(),
        call,
        get,
    }
}

/// `get_<name>_cdf_mut(arg)` for every `arg` in a range.
macro_rules! each {
    ($rows:ident, $name:literal, $method:ident, $range:expr) => {
        for i in $range {
            $rows.push(row($name, format!("{i}"), Box::new(move |c| c.$method(i))));
        }
    };
}

/// `get_<name>_cdf_mut(a, b)` for every `a` and `b` in two ranges.
macro_rules! each2 {
    ($rows:ident, $name:literal, $method:ident, $a:expr, $b:expr) => {
        for a in $a {
            for b in $b {
                $rows.push(row(
                    $name,
                    format!("{a},{b}"),
                    Box::new(move |c| c.$method(a, b)),
                ));
            }
        }
    };
}

/// The `tile::BlockSize` variants in declaration order, as the oracle names them.
const BLOCK_SIZES: [(BlockSize, &str); 24] = [
    (BlockSize::Block4x4, "4x4"),
    (BlockSize::Block4x8, "4x8"),
    (BlockSize::Block8x4, "8x4"),
    (BlockSize::Block8x8, "8x8"),
    (BlockSize::Block8x16, "8x16"),
    (BlockSize::Block16x8, "16x8"),
    (BlockSize::Block16x16, "16x16"),
    (BlockSize::Block16x32, "16x32"),
    (BlockSize::Block32x16, "32x16"),
    (BlockSize::Block32x32, "32x32"),
    (BlockSize::Block32x64, "32x64"),
    (BlockSize::Block64x32, "64x32"),
    (BlockSize::Block64x64, "64x64"),
    (BlockSize::Block64x128, "64x128"),
    (BlockSize::Block128x64, "128x64"),
    (BlockSize::Block128x128, "128x128"),
    (BlockSize::Block16x4, "16x4"),
    (BlockSize::Block32x8, "32x8"),
    (BlockSize::Block64x16, "64x16"),
    (BlockSize::Block128x32, "128x32"),
    (BlockSize::Block4x16, "4x16"),
    (BlockSize::Block8x32, "8x32"),
    (BlockSize::Block16x64, "16x64"),
    (BlockSize::Block32x128, "32x128"),
];

/// Transform sizes the residual reader passes to the `eob_bin` accessors (dims capped at 32).
const EOB_DIMS: [u32; 4] = [4, 8, 16, 32];

/// Every accessor call over its whole argument range.
fn rows() -> Vec<Row> {
    let mut rows = Vec::new();
    each2!(rows, "partition", get_partition_cdf_mut, 2u8..=7, 0u8..4);
    each!(rows, "skip", get_skip_cdf_mut, 0u8..3);
    each!(rows, "skip_mode", get_skip_mode_cdf_mut, 0u8..3);
    each!(rows, "intra", get_intra_cdf_mut, 0u8..4);
    each!(rows, "y_mode", get_y_mode_cdf_mut, 0u8..4);
    each!(rows, "motion_mode", get_motion_mode_cdf_mut, 0u8..17);
    each!(rows, "obmc", get_obmc_cdf_mut, 0u8..17);
    each!(rows, "interintra", get_interintra_cdf_mut, 0u8..4);
    each!(rows, "interintra_mode", get_interintra_mode_cdf_mut, 0u8..4);
    each!(
        rows,
        "interintra_wedge",
        get_interintra_wedge_cdf_mut,
        0u8..7
    );
    each!(rows, "wedge_comp", get_wedge_comp_cdf_mut, 0u8..9);
    each!(rows, "wedge_idx", get_wedge_idx_cdf_mut, 0u8..9);
    each!(rows, "mask_comp", get_mask_comp_cdf_mut, 0u8..6);
    each!(rows, "jnt_comp", get_jnt_comp_cdf_mut, 0u8..6);
    each2!(rows, "filter", get_filter_cdf_mut, 0u8..2, 0u8..8);
    each!(rows, "drl_bit", get_drl_bit_cdf_mut, 0u8..3);
    each!(rows, "seg_pred", get_seg_pred_cdf_mut, 0u8..3);
    each!(rows, "seg_id", get_seg_id_cdf_mut, 0u8..3);
    each2!(rows, "pal_y", get_pal_y_cdf_mut, 0u8..7, 0u8..3);
    each!(rows, "pal_uv", get_pal_uv_cdf_mut, 0u8..2);
    each2!(rows, "pal_sz", get_pal_sz_cdf_mut, 0usize..2, 0u8..7);
    for plane in 0usize..2 {
        for size in 2u8..=8 {
            for ctx in 0u8..5 {
                rows.push(row(
                    "color_map",
                    format!("{plane},{size},{ctx}"),
                    Box::new(move |c| c.get_color_map_cdf_mut(plane, size, ctx)),
                ));
            }
        }
    }
    each!(rows, "angle_delta", get_angle_delta_cdf_mut, 0u8..8);
    for cfl in [false, true] {
        for mode in 0u8..13 {
            rows.push(row(
                "uv_mode",
                format!("{},{mode}", u8::from(cfl)),
                Box::new(move |c| c.get_uv_mode_cdf_mut(cfl, mode)),
            ));
        }
    }
    rows.push(row(
        "cfl_sign",
        String::new(),
        Box::new(|c| c.get_cfl_sign_cdf_mut()),
    ));
    each!(rows, "cfl_alpha", get_cfl_alpha_cdf_mut, 0u8..6);
    for (bs, name) in BLOCK_SIZES {
        rows.push(row(
            "use_filter_intra",
            name.to_string(),
            Box::new(move |c| c.get_use_filter_intra_cdf_mut(bs)),
        ));
    }
    rows.push(row(
        "filter_intra_mode",
        String::new(),
        Box::new(|c| c.get_filter_intra_mode_cdf_mut()),
    ));
    each2!(rows, "txpart", get_txpart_cdf_mut, 0u8..7, 0u8..3);
    each2!(rows, "kfym", get_kfym_cdf_mut, 0u8..5, 0u8..5);
    each!(rows, "newmv_mode", get_newmv_mode_cdf_mut, 0u8..6);
    each!(rows, "globalmv_mode", get_globalmv_mode_cdf_mut, 0u8..2);
    each!(rows, "refmv_mode", get_refmv_mode_cdf_mut, 0u8..6);
    each!(rows, "compound_mode", get_compound_mode_cdf_mut, 0u8..8);
    rows.push(row(
        "mv_joint",
        String::new(),
        Box::new(|c| c.get_mv_joint_cdf_mut()),
    ));
    for comp in 0usize..2 {
        let mv = |field: String, get: Get| row("mv_comp", format!("{comp}.{field}"), get);
        rows.push(mv(
            "sign".into(),
            Box::new(move |c| &mut c.get_mv_component_cdfs_mut(comp).sign),
        ));
        rows.push(mv(
            "classes".into(),
            Box::new(move |c| &mut c.get_mv_component_cdfs_mut(comp).classes),
        ));
        rows.push(mv(
            "class0".into(),
            Box::new(move |c| &mut c.get_mv_component_cdfs_mut(comp).class0),
        ));
        for i in 0..2 {
            rows.push(mv(
                format!("class0_fp{i}"),
                Box::new(move |c| &mut c.get_mv_component_cdfs_mut(comp).class0_fp[i]),
            ));
        }
        for i in 0..10 {
            rows.push(mv(
                format!("class_n{i}"),
                Box::new(move |c| &mut c.get_mv_component_cdfs_mut(comp).class_n[i]),
            ));
        }
        rows.push(mv(
            "class_n_fp".into(),
            Box::new(move |c| &mut c.get_mv_component_cdfs_mut(comp).class_n_fp),
        ));
        rows.push(mv(
            "class0_hp".into(),
            Box::new(move |c| &mut c.get_mv_component_cdfs_mut(comp).class0_hp),
        ));
        rows.push(mv(
            "class_n_hp".into(),
            Box::new(move |c| &mut c.get_mv_component_cdfs_mut(comp).class_n_hp),
        ));
    }
    rows.push(row(
        "delta_q",
        String::new(),
        Box::new(|c| c.get_delta_q_cdf_mut()),
    ));
    each!(rows, "delta_lf", get_delta_lf_cdf_mut, 0usize..5);

    each2!(rows, "txb_skip", get_txb_skip_cdf_mut, 0usize..5, 0u8..7);
    each2!(
        rows,
        "txb_skip_chroma",
        get_txb_skip_cdf_chroma_mut,
        0usize..4,
        0u8..6
    );
    each2!(
        rows,
        "eob_hi_bit",
        get_eob_hi_bit_cdf_mut,
        0usize..5,
        0u8..11
    );
    each2!(
        rows,
        "eob_hi_bit_chroma",
        get_eob_hi_bit_cdf_chroma_mut,
        0usize..4,
        0u8..11
    );
    each2!(
        rows,
        "coeff_base_eob",
        get_coeff_base_eob_cdf_mut,
        0usize..5,
        0u8..4
    );
    each2!(
        rows,
        "coeff_base_eob_chroma",
        get_coeff_base_eob_cdf_chroma_mut,
        0usize..4,
        0u8..4
    );
    each2!(
        rows,
        "coeff_base",
        get_coeff_base_cdf_mut,
        0usize..5,
        0u8..41
    );
    each2!(
        rows,
        "coeff_base_chroma",
        get_coeff_base_cdf_chroma_mut,
        0usize..4,
        0u8..41
    );
    each2!(rows, "coeff_br", get_coeff_br_cdf_mut, 0usize..4, 0u8..21);
    each2!(
        rows,
        "coeff_br_chroma",
        get_coeff_br_cdf_chroma_mut,
        0usize..4,
        0u8..21
    );
    each!(rows, "dc_sign", get_dc_sign_cdf_mut, 0u8..3);
    each!(rows, "dc_sign_chroma", get_dc_sign_cdf_chroma_mut, 0u8..3);
    for w in EOB_DIMS {
        for h in EOB_DIMS {
            for is_1d in [false, true] {
                let args = format!("{w},{h},{}", u8::from(is_1d));
                // One CDF per coefficient count, and one per 1-D flag up to 256 coefficients.
                let slot = format!("{} {}", w * h, u8::from(is_1d && w * h <= 256));
                let mut luma = row(
                    "eob_bin",
                    args.clone(),
                    Box::new(move |c| c.get_eob_bin_cdf_mut(w, h, is_1d)),
                );
                luma.slot = format!("eob_bin {slot}");
                let mut chroma = row(
                    "eob_bin_chroma",
                    args,
                    Box::new(move |c| c.get_eob_bin_cdf_chroma_mut(w, h, is_1d)),
                );
                chroma.slot = format!("eob_bin_chroma {slot}");
                rows.extend([luma, chroma]);
            }
        }
    }

    each2!(
        rows,
        "txtp_intra1",
        get_txtp_intra1_cdf_mut,
        0usize..2,
        0u8..13
    );
    each2!(
        rows,
        "txtp_intra2",
        get_txtp_intra2_cdf_mut,
        0usize..3,
        0u8..13
    );
    each!(rows, "txtp_inter1", get_txtp_inter1_cdf_mut, 0usize..2);
    rows.push(row(
        "txtp_inter2",
        String::new(),
        Box::new(|c| c.get_txtp_inter2_cdf_mut()),
    ));
    each!(rows, "txtp_inter3", get_txtp_inter3_cdf_mut, 0usize..4);
    each2!(rows, "txsz", get_txsz_cdf_mut, 1usize..5, 0u8..3);
    each!(rows, "comp_mode", get_comp_mode_cdf_mut, 0u8..5);
    each!(rows, "comp_ref_type", get_comp_ref_type_cdf_mut, 0u8..5);
    each!(rows, "single_ref_p1", get_single_ref_p1_cdf_mut, 0u8..3);
    each!(rows, "single_ref_p2", get_single_ref_p2_cdf_mut, 0u8..3);
    each!(rows, "single_ref_p3", get_single_ref_p3_cdf_mut, 0u8..3);
    each!(rows, "single_ref_p4", get_single_ref_p4_cdf_mut, 0u8..3);
    each!(rows, "single_ref_p5", get_single_ref_p5_cdf_mut, 0u8..3);
    each!(rows, "single_ref_p6", get_single_ref_p6_cdf_mut, 0u8..3);
    each!(rows, "comp_ref", get_comp_ref_cdf_mut, 0u8..3);
    each!(rows, "comp_ref_p1", get_comp_ref_p1_cdf_mut, 0u8..3);
    each!(rows, "comp_ref_p2", get_comp_ref_p2_cdf_mut, 0u8..3);
    each!(rows, "comp_bwdref", get_comp_bwdref_cdf_mut, 0u8..3);
    each!(rows, "comp_bwdref_p1", get_comp_bwdref_p1_cdf_mut, 0u8..3);
    each!(rows, "uni_comp_ref", get_uni_comp_ref_cdf_mut, 0u8..3);
    each!(rows, "uni_comp_ref_p1", get_uni_comp_ref_p1_cdf_mut, 0u8..3);
    each!(rows, "uni_comp_ref_p2", get_uni_comp_ref_p2_cdf_mut, 0u8..3);
    rows.push(row(
        "use_intrabc",
        String::new(),
        Box::new(|c| c.get_use_intrabc_cdf_mut()),
    ));
    rows.push(row(
        "restore_switchable",
        String::new(),
        Box::new(|c| c.get_restore_switchable_cdf_mut()),
    ));
    rows.push(row(
        "restore_wiener",
        String::new(),
        Box::new(|c| c.get_restore_wiener_cdf_mut()),
    ));
    rows.push(row(
        "restore_sgrproj",
        String::new(),
        Box::new(|c| c.get_restore_sgrproj_cdf_mut()),
    ));
    rows
}

/// `<call> <v> <v> ...` per row, as the oracle script writes them.
fn text(row: &Row, ctx: &mut CdfContext) -> String {
    let values: Vec<String> = (row.get)(ctx).iter().map(u16::to_string).collect();
    format!("{} {}\n", row.call, values.join(" "))
}

fn fnv1a64(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// `(accessor, qcat) -> (rows, digest)` from `cdf_defaults_oracle.txt`.
fn oracle() -> BTreeMap<(String, u8), (usize, String)> {
    include_str!("cdf_defaults_oracle.txt")
        .lines()
        .map(|line| {
            let f: Vec<&str> = line.split(' ').collect();
            let key = (f[0].to_string(), f[1].parse().unwrap());
            (key, (f[2].parse().unwrap(), f[3].to_string()))
        })
        .collect()
}

/// Sorted row texts per accessor, for one qindex bucket.
fn dump(ctx: &mut CdfContext, rows: &[Row]) -> BTreeMap<&'static str, Vec<String>> {
    let mut out: BTreeMap<&'static str, Vec<String>> = BTreeMap::new();
    for r in rows {
        out.entry(r.name).or_default().push(text(r, ctx));
    }
    for lines in out.values_mut() {
        lines.sort();
    }
    out
}

#[test]
fn every_default_cdf_matches_the_spec_tables() {
    let rows = rows();
    let oracle = oracle();
    let names: BTreeSet<&str> = rows.iter().map(|r| r.name).collect();
    let oracle_names: BTreeSet<&str> = oracle.keys().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, oracle_names, "accessors here vs in the oracle");

    let mut wrong = Vec::new();
    for qcat in 0u8..4 {
        let mut ctx = CdfContext::new_with_qcat(qcat);
        for (name, lines) in dump(&mut ctx, &rows) {
            let digest = format!("{:016x}", fnv1a64(lines.concat().as_bytes()));
            let (count, expected) = &oracle[&(name.to_string(), qcat)];
            if (lines.len(), &digest) != (*count, expected) {
                wrong.push(format!("{name} q{qcat}:\n{}", lines.concat()));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "differs from the spec:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn a_qcat_past_three_is_the_highest_bucket_and_new_is_the_lowest() {
    let rows = rows();
    let all = |ctx: &mut CdfContext| dump(ctx, &rows);
    let top = all(&mut CdfContext::new_with_qcat(3));
    for qcat in [4, 5, 200, u8::MAX] {
        assert!(
            all(&mut CdfContext::new_with_qcat(qcat)) == top,
            "qcat {qcat}"
        );
    }
    let lowest = all(&mut CdfContext::new_with_qcat(0));
    assert!(all(&mut CdfContext::new()) == lowest);
    assert!(all(&mut CdfContext::default()) == lowest);
    // The buckets are really different tables, not one table four times.
    for qcat in 1..4 {
        assert!(
            all(&mut CdfContext::new_with_qcat(qcat)) != lowest,
            "qcat {qcat}"
        );
    }
}

/// Every default row is a CDF the decoder can use: descending, ending in a 0 boundary, then a
/// zero count, and at least two symbols except the one never-read 4x4 partition slot.
#[test]
fn every_default_row_is_a_well_formed_descending_cdf() {
    for qcat in 0u8..4 {
        let mut ctx = CdfContext::new_with_qcat(qcat);
        for r in rows() {
            let cdf = (r.get)(&mut ctx);
            let n = cdf.len() - 1;
            let at = format!("{} q{qcat}: {cdf:?}", r.call);
            assert_eq!(cdf[n], 0, "count starts at 0, {at}");
            assert_eq!(cdf[n - 1], 0, "last boundary is 0, {at}");
            assert!(
                cdf[..n].windows(2).all(|w| w[0] >= w[1]),
                "descending, {at}"
            );
            assert!(cdf[0] < 32768, "first symbol has some probability, {at}");
            assert!(n >= 2 || r.call.starts_with("partition(2,"), "{at}");
        }
    }
}

/// Writing through one call changes that call's CDF and no other: no two calls share storage
/// unless they are meant to (`eob_bin` of a transform and its transpose, and of both 1-D flags
/// from 512 coefficients up).
#[test]
fn every_accessor_call_reaches_its_own_cdf() {
    let rows = rows();
    let mut ctx = CdfContext::new();
    for r in &rows {
        *(r.get)(&mut ctx).last_mut().unwrap() = 99;
        let touched: Vec<&str> = rows
            .iter()
            .filter(|o| *(o.get)(&mut ctx).last().unwrap() == 99)
            .map(|o| o.call.as_str())
            .collect();
        let meant: Vec<&str> = rows
            .iter()
            .filter(|o| o.slot == r.slot)
            .map(|o| o.call.as_str())
            .collect();
        assert_eq!(touched, meant, "writing {}", r.call);
        *(r.get)(&mut ctx).last_mut().unwrap() = 0;
    }
}

/// The address of the CDF a call hands out.
fn at(cdf: &mut [u16]) -> *const u16 {
    cdf.as_ptr()
}

/// An argument past an accessor's range selects its last slot (and a block-size log2 below 4x4,
/// or a `tx_depth` class below 1, the first): callers derive these from block geometry, and a
/// wrong one must not panic.
#[test]
fn an_out_of_range_argument_selects_the_nearest_slot() {
    let mut c = CdfContext::new();
    macro_rules! same {
        ($method:ident($($far:expr),*) == ($($near:expr),*)) => {
            assert_eq!(
                at(c.$method($($far),*)),
                at(c.$method($($near),*)),
                "{}({})",
                stringify!($method),
                stringify!($($far),*)
            );
        };
    }
    for big in [u8::MAX, 100] {
        same!(get_partition_cdf_mut(big, big) == (7, 3));
        same!(get_skip_cdf_mut(big) == (2));
        same!(get_skip_mode_cdf_mut(big) == (2));
        same!(get_intra_cdf_mut(big) == (3));
        same!(get_y_mode_cdf_mut(big) == (3));
        same!(get_motion_mode_cdf_mut(big) == (16));
        same!(get_obmc_cdf_mut(big) == (16));
        same!(get_interintra_cdf_mut(big) == (3));
        same!(get_interintra_mode_cdf_mut(big) == (3));
        same!(get_interintra_wedge_cdf_mut(big) == (6));
        same!(get_wedge_comp_cdf_mut(big) == (8));
        same!(get_wedge_idx_cdf_mut(big) == (8));
        same!(get_mask_comp_cdf_mut(big) == (5));
        same!(get_jnt_comp_cdf_mut(big) == (5));
        same!(get_filter_cdf_mut(big, big) == (1, 7));
        same!(get_drl_bit_cdf_mut(big) == (2));
        same!(get_seg_pred_cdf_mut(big) == (2));
        same!(get_seg_id_cdf_mut(big) == (2));
        same!(get_pal_y_cdf_mut(big, big) == (6, 2));
        same!(get_pal_uv_cdf_mut(big) == (1));
        same!(get_pal_sz_cdf_mut(usize::from(big), big) == (1, 6));
        same!(get_color_map_cdf_mut(usize::from(big), big, big) == (1, 8, 4));
        same!(get_angle_delta_cdf_mut(big) == (7));
        same!(get_uv_mode_cdf_mut(true, big) == (true, 12));
        same!(get_cfl_alpha_cdf_mut(big) == (5));
        same!(get_txpart_cdf_mut(big, big) == (6, 2));
        same!(get_kfym_cdf_mut(big, big) == (4, 4));
        same!(get_newmv_mode_cdf_mut(big) == (5));
        same!(get_globalmv_mode_cdf_mut(big) == (1));
        same!(get_refmv_mode_cdf_mut(big) == (5));
        same!(get_compound_mode_cdf_mut(big) == (7));
        same!(get_delta_lf_cdf_mut(usize::from(big)) == (4));
        same!(get_txb_skip_cdf_mut(usize::from(big), big) == (4, 6));
        same!(get_txb_skip_cdf_chroma_mut(usize::from(big), big) == (3, 5));
        same!(get_eob_hi_bit_cdf_mut(usize::from(big), big) == (4, 10));
        same!(get_eob_hi_bit_cdf_chroma_mut(usize::from(big), big) == (3, 10));
        same!(get_coeff_base_eob_cdf_mut(usize::from(big), big) == (4, 3));
        same!(get_coeff_base_eob_cdf_chroma_mut(usize::from(big), big) == (3, 3));
        same!(get_coeff_base_cdf_mut(usize::from(big), big) == (4, 40));
        same!(get_coeff_base_cdf_chroma_mut(usize::from(big), big) == (3, 40));
        same!(get_coeff_br_cdf_mut(usize::from(big), big) == (3, 20));
        same!(get_coeff_br_cdf_chroma_mut(usize::from(big), big) == (3, 20));
        same!(get_dc_sign_cdf_mut(big) == (2));
        same!(get_dc_sign_cdf_chroma_mut(big) == (2));
        same!(get_txtp_intra1_cdf_mut(usize::from(big), big) == (1, 12));
        same!(get_txtp_intra2_cdf_mut(usize::from(big), big) == (2, 12));
        same!(get_txtp_inter1_cdf_mut(usize::from(big)) == (1));
        same!(get_txtp_inter3_cdf_mut(usize::from(big)) == (3));
        same!(get_txsz_cdf_mut(usize::from(big), big) == (4, 2));
        same!(get_comp_mode_cdf_mut(big) == (4));
        same!(get_comp_ref_type_cdf_mut(big) == (4));
        same!(get_single_ref_p1_cdf_mut(big) == (2));
        same!(get_single_ref_p2_cdf_mut(big) == (2));
        same!(get_single_ref_p3_cdf_mut(big) == (2));
        same!(get_single_ref_p4_cdf_mut(big) == (2));
        same!(get_single_ref_p5_cdf_mut(big) == (2));
        same!(get_single_ref_p6_cdf_mut(big) == (2));
        same!(get_comp_ref_cdf_mut(big) == (2));
        same!(get_comp_ref_p1_cdf_mut(big) == (2));
        same!(get_comp_ref_p2_cdf_mut(big) == (2));
        same!(get_comp_bwdref_cdf_mut(big) == (2));
        same!(get_comp_bwdref_p1_cdf_mut(big) == (2));
        same!(get_uni_comp_ref_cdf_mut(big) == (2));
        same!(get_uni_comp_ref_p1_cdf_mut(big) == (2));
        same!(get_uni_comp_ref_p2_cdf_mut(big) == (2));
    }
    for huge in [usize::MAX, 1 << 40] {
        same!(get_pal_sz_cdf_mut(huge, 0) == (1, 0));
        same!(get_color_map_cdf_mut(huge, 2, 0) == (1, 2, 0));
        same!(get_delta_lf_cdf_mut(huge) == (4));
        same!(get_txb_skip_cdf_mut(huge, 0) == (4, 0));
        same!(get_txsz_cdf_mut(huge, 0) == (4, 0));
        same!(get_coeff_br_cdf_mut(huge, 0) == (3, 0));
        same!(get_txtp_inter3_cdf_mut(huge) == (3));
        assert_eq!(
            at(&mut c.get_mv_component_cdfs_mut(huge).sign),
            at(&mut c.get_mv_component_cdfs_mut(1).sign)
        );
    }
    // Below the range: log2 0 and 1 are the 4x4 slot, a tx_depth class of 0 is 8x8's.
    same!(get_partition_cdf_mut(0, 1) == (2, 1));
    same!(get_partition_cdf_mut(1, 1) == (2, 1));
    same!(get_txsz_cdf_mut(0, 1) == (1, 1));
    // A palette of fewer than two colours is the two-colour slot.
    same!(get_color_map_cdf_mut(0, 0, 1) == (0, 2, 1));
    same!(get_color_map_cdf_mut(0, 1, 1) == (0, 2, 1));
}

/// `eob_bin` picks its table by coefficient count only, so a transform and its transpose share
/// a row; past 512 coefficients (a 64-sample side) everything is the 1024 table, and an empty
/// transform falls in the smallest one.
#[test]
fn eob_bin_picks_the_table_by_area() {
    let mut c = CdfContext::new();
    for is_1d in [false, true] {
        for (w, h) in [(4, 8), (8, 16), (16, 32), (4, 16), (8, 32)] {
            assert_eq!(
                at(c.get_eob_bin_cdf_mut(w, h, is_1d)),
                at(c.get_eob_bin_cdf_mut(h, w, is_1d))
            );
            assert_eq!(
                at(c.get_eob_bin_cdf_chroma_mut(w, h, is_1d)),
                at(c.get_eob_bin_cdf_chroma_mut(h, w, is_1d))
            );
        }
        for (w, h) in [(0, 0), (0, 32), (1, 1), (2, 8)] {
            assert_eq!(
                at(c.get_eob_bin_cdf_mut(w, h, is_1d)),
                at(c.get_eob_bin_cdf_mut(4, 4, is_1d))
            );
            assert_eq!(
                at(c.get_eob_bin_cdf_chroma_mut(w, h, is_1d)),
                at(c.get_eob_bin_cdf_chroma_mut(4, 4, is_1d))
            );
        }
        for (w, h) in [(64, 64), (64, 32), (64, 16), (1024, 1024)] {
            assert_eq!(
                at(c.get_eob_bin_cdf_mut(w, h, is_1d)),
                at(c.get_eob_bin_cdf_mut(32, 32, false))
            );
            assert_eq!(
                at(c.get_eob_bin_cdf_chroma_mut(w, h, is_1d)),
                at(c.get_eob_bin_cdf_chroma_mut(32, 32, false))
            );
        }
        // Between two real areas, a count goes to the next larger table.
        for (w, h, real) in [(17, 1, (4, 8)), (33, 1, (8, 8)), (129, 1, (16, 16))] {
            assert_eq!(
                at(c.get_eob_bin_cdf_mut(w, h, is_1d)),
                at(c.get_eob_bin_cdf_mut(real.0, real.1, is_1d))
            );
        }
    }
    // 16x32 and larger have no 1-D axis: both flags give the same CDF.
    for (w, h) in [(16, 32), (32, 32)] {
        assert_eq!(
            at(c.get_eob_bin_cdf_mut(w, h, false)),
            at(c.get_eob_bin_cdf_mut(w, h, true))
        );
        assert_eq!(
            at(c.get_eob_bin_cdf_chroma_mut(w, h, false)),
            at(c.get_eob_bin_cdf_chroma_mut(w, h, true))
        );
    }
}

/// Which CDFs the end-of-frame save takes from the tile, transcribed from dav1d's
/// `dav1d_cdf_thread_update` (`src/cdf.c`): the `memcpy` up to `m.intrabc` plus the coefficient
/// CDFs for every frame, the `m.y_mode`..`kfym` range (the rest of the mode CDFs and the motion
/// vector CDFs) only for inter frames, and `intrabc`/`kfym` never. dav1d field names in comments
/// where they differ.
const ALWAYS: &[&str] = &[
    "uv_mode",
    "partition",
    "cfl_alpha",
    "txtp_inter1",
    "txtp_inter2",
    "txtp_intra1",
    "txtp_intra2",
    "cfl_sign",
    "angle_delta",
    "filter_intra_mode", // filter_intra
    "seg_id",
    "pal_sz",
    "color_map",
    "txsz",
    "delta_q",
    "delta_lf",
    "restore_switchable",
    "restore_wiener",
    "restore_sgrproj",
    "txtp_inter3",
    "use_filter_intra",
    "txpart",
    "skip",
    "pal_y",
    "pal_uv",
    // coef.*: eob_bin_*, eob_base_tok, base_tok, br_tok, eob_hi_bit, skip, dc_sign
    "eob_bin",
    "eob_bin_chroma",
    "coeff_base_eob",
    "coeff_base_eob_chroma",
    "coeff_base",
    "coeff_base_chroma",
    "coeff_br",
    "coeff_br_chroma",
    "eob_hi_bit",
    "eob_hi_bit_chroma",
    "txb_skip",
    "txb_skip_chroma",
    "dc_sign",
    "dc_sign_chroma",
];
const INTER_ONLY: &[&str] = &[
    "y_mode",
    "wedge_idx",
    "compound_mode", // comp_inter_mode
    "filter",
    "interintra_mode",
    "motion_mode",
    "skip_mode",
    "newmv_mode",
    "globalmv_mode",
    "refmv_mode",
    "drl_bit",
    "intra",
    "comp_mode",     // comp
    "comp_ref_type", // comp_dir
    "jnt_comp",
    "mask_comp",
    "wedge_comp",
    // ref
    "single_ref_p1",
    "single_ref_p2",
    "single_ref_p3",
    "single_ref_p4",
    "single_ref_p5",
    "single_ref_p6",
    // comp_fwd_ref, comp_bwd_ref, comp_uni_ref
    "comp_ref",
    "comp_ref_p1",
    "comp_ref_p2",
    "comp_bwdref",
    "comp_bwdref_p1",
    "uni_comp_ref",
    "uni_comp_ref_p1",
    "uni_comp_ref_p2",
    "seg_pred",
    "interintra",
    "interintra_wedge",
    "obmc",
    "mv_comp",
    "mv_joint", // mv.comp[], mv.joint
];
const NEVER: &[&str] = &["use_intrabc", "kfym"];

#[test]
fn the_frame_end_save_takes_each_cdf_from_where_dav1d_does() {
    let rows = rows();
    let names: BTreeSet<&str> = rows.iter().map(|r| r.name).collect();
    let listed: BTreeSet<&str> = ALWAYS
        .iter()
        .chain(INTER_ONLY)
        .chain(NEVER)
        .copied()
        .collect();
    assert_eq!(names, listed, "every accessor in exactly one group");
    assert_eq!(listed.len(), ALWAYS.len() + INTER_ONLY.len() + NEVER.len());

    let mut start = CdfContext::new_with_qcat(1);
    let mut tile = start.clone();
    for r in &rows {
        let cdf = (r.get)(&mut tile);
        cdf[0] = cdf[0].wrapping_add(1); // an adapted value
        *cdf.last_mut().unwrap() = 7; // and its counter
    }
    for frame_is_intra in [false, true] {
        let mut saved = start.saved_at_frame_end(&tile, frame_is_intra);
        for r in &rows {
            let taken =
                ALWAYS.contains(&r.name) || (!frame_is_intra && INTER_ONLY.contains(&r.name));
            let mut expected = (r.get)(if taken { &mut tile } else { &mut start }).to_vec();
            if taken {
                *expected.last_mut().unwrap() = 0;
            }
            assert_eq!(
                (r.get)(&mut saved),
                &expected[..],
                "{} (intra frame: {frame_is_intra})",
                r.call
            );
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Adapting any default CDF with any symbols keeps it a CDF (descending, below 32768, last
    /// boundary 0) and its counter saturating at 32 -- the save then hands back the same values
    /// with the counter cleared.
    #[test]
    fn any_default_cdf_stays_a_cdf_under_adaptation(
        pick in any::<prop::sample::Index>(),
        qcat in 0u8..4,
        symbols in prop::collection::vec(any::<prop::sample::Index>(), 0..80),
    ) {
        let rows = rows();
        let r = &rows[pick.index(rows.len())];
        let start = CdfContext::new_with_qcat(qcat);
        let mut tile = start.clone();
        let n_symbols = (r.get)(&mut tile).len() - 1;
        for s in &symbols {
            update_cdf((r.get)(&mut tile), s.index(n_symbols) as u8);
        }
        let cdf = (r.get)(&mut tile).to_vec();
        prop_assert!(cdf[..n_symbols].windows(2).all(|w| w[0] >= w[1]), "{}: {cdf:?}", r.call);
        prop_assert!(cdf[0] <= 32768, "{}: {cdf:?}", r.call);
        prop_assert_eq!(cdf[n_symbols - 1], 0, "{}: {:?}", &r.call, &cdf);
        prop_assert_eq!(usize::from(cdf[n_symbols]), symbols.len().min(32));

        let mut saved = start.saved_at_frame_end(&tile, false);
        let kept = (r.get)(&mut saved).to_vec();
        if NEVER.contains(&r.name) {
            prop_assert_eq!(kept, (r.get)(&mut start.clone()).to_vec());
        } else {
            prop_assert_eq!(&kept[..n_symbols], &cdf[..n_symbols]);
            prop_assert_eq!(kept[n_symbols], 0);
        }
    }
}

bitvue_test_alloc::install!();
