//! PPS (H.266 7.3.2.5) boundary values and the 7.4.3.5 requirements against its SPS (#975):
//! tiles (6.5.1 explicit and repeated sizes, level limits), rectangular slices (multi-tile,
//! explicit heights in a tile, `pps_tile_idx_delta_val`, inferred heights), and every
//! `check_with_sps` rule at and one past its limit. Values go through the bits (written by
//! `common::hl::write_pps`, parsed back), so the syntax conditions are tested too.

bitvue_test_alloc::install!();

mod common;

use bitvue_vvc::pps::{CtbRect, Pps, RectSlice, MAX_TILE_COLUMNS};
use bitvue_vvc::sps::SubpicLayout;
use bitvue_vvc::{parse_pps, Sps};
use common::hl::{tile_sizes, write_pps};
use common::{base_sps, W};
use proptest::prelude::*;

/// 256x128, CTU 32: 8x4 CTBs.
fn sps() -> Sps {
    let mut s = base_sps();
    s.sps_log2_ctu_size_minus5 = 0;
    s.sps_pic_width_max_in_luma_samples = 256;
    s.sps_pic_height_max_in_luma_samples = 128;
    s.subpics = vec![SubpicLayout {
        width_minus1: 7,
        height_minus1: 3,
        treated_as_pic_flag: true,
        ..SubpicLayout::default()
    }];
    s
}

fn pps() -> Pps {
    Pps {
        pps_pic_width_in_luma_samples: 256,
        pps_pic_height_in_luma_samples: 128,
        ..Pps::default()
    }
}

/// A partitioned PPS with the given explicit tile sizes and one slice per picture unless set.
fn tiled(cols: &[u32], rows: &[u32]) -> Pps {
    Pps {
        pps_no_pic_partition_flag: false,
        pps_log2_ctu_size_minus5: Some(0),
        pps_num_exp_tile_columns_minus1: cols.len() as u32 - 1,
        pps_tile_column_width_minus1: cols.to_vec(),
        pps_num_exp_tile_rows_minus1: rows.len() as u32 - 1,
        pps_tile_row_height_minus1: rows.to_vec(),
        pps_rect_slice_flag: true,
        pps_single_slice_per_subpic_flag: true,
        ..pps()
    }
}

fn round_trip(p: &Pps) -> Result<Pps, String> {
    let mut w = W::new();
    write_pps(&mut w, p);
    parse_pps(&w.bytes()[2..]).map_err(|e| e.to_string())
}

fn err(p: &Pps) -> String {
    round_trip(p).expect_err("parsed")
}

fn rects(p: &Pps) -> Vec<Vec<(u32, u32, u32, u32)>> {
    p.slices(&sps())
        .unwrap()
        .iter()
        .map(|s| s.rects.iter().map(|r| (r.x0, r.x1, r.y0, r.y1)).collect())
        .collect()
}

/// 6.5.1: explicit sizes, then the last one repeated, then the remainder.
#[test]
fn tile_sizes_explicit_repeated_remainder() {
    for (cols, want) in [
        (vec![0], vec![1; 8]),
        (vec![2], vec![3, 3, 2]),
        (vec![0, 4], vec![1, 5, 2]),
        (vec![7], vec![8]),
        (vec![1, 1, 1, 1], vec![2, 2, 2, 2]),
        (vec![6], vec![7, 1]),
    ] {
        let p = round_trip(&tiled(&cols, &[3])).unwrap();
        let t = p.tile_layout(&sps());
        assert_eq!(t.col_width_val, want, "{cols:?}");
        assert_eq!(t.col_bd.last(), Some(&8));
        assert_eq!(tile_sizes(&cols, 8), want, "writer agrees");
        p.check_with_sps(&sps()).unwrap();
    }
    // One past: explicit widths summing past the picture.
    assert!(err(&tiled(&[4, 3], &[3])).contains("larger than the picture"));
    // pps_tile_column_width_minus1 = PicWidthInCtbsY is out of range already.
    assert!(err(&tiled(&[8], &[3])).contains("pps_tile_column_width_minus1"));
    // pps_num_exp_tile_columns_minus1 = PicWidthInCtbsY (9 explicit columns for 8 CTBs).
    assert!(err(&tiled(&[0; 9], &[3])).contains("pps_num_exp_tile_columns_minus1"));
}

/// Level 6.3: at most 30 tile columns; 30 is fine, 31 is not.
#[test]
fn tile_column_limit() {
    let mut s = sps();
    s.sps_pic_width_max_in_luma_samples = 32 * 31;
    s.subpics[0].width_minus1 = 30;
    let mut p = tiled(&[0], &[3]);
    p.pps_pic_width_in_luma_samples = 32 * 30;
    let e = round_trip(&p);
    assert_eq!(
        e.unwrap().tile_layout(&s).num_tile_columns(),
        MAX_TILE_COLUMNS
    );
    p.pps_pic_width_in_luma_samples = 32 * 31;
    assert!(err(&p).contains("more than 30"), "{}", err(&p));
}

/// Rectangular slices: multi-tile slices, a tile split by explicit heights (the last
/// repeated and the remainder), and the inferred last slice.
#[test]
fn rect_slices_with_explicit_heights() {
    // 2 tile columns (4+4) and 1 tile row of 4 CTB rows.
    let mut p = tiled(&[3], &[3]);
    p.pps_rect_slice_flag = true;
    p.pps_single_slice_per_subpic_flag = false;
    p.pps_loop_filter_across_tiles_enabled_flag = true;
    // Tile 0 in 3 slices: explicit heights 1 and 2, then the 1-row remainder.
    p.pps_num_slices_in_pic_minus1 = 3;
    p.pps_slice_width_in_tiles_minus1 = vec![0, 0, 0, 0];
    p.pps_slice_height_in_tiles_minus1 = vec![0; 4];
    p.pps_num_exp_slices_in_tile = vec![2, 0, 0, 0];
    p.pps_exp_slice_height_in_ctus_minus1 = vec![vec![0, 1], vec![], vec![], vec![]];
    p.pps_tile_idx_delta_val = vec![0; 4];
    let q = round_trip(&p).unwrap();
    assert_eq!(
        rects(&q),
        vec![
            vec![(0, 4, 0, 1)],
            vec![(0, 4, 1, 3)],
            vec![(0, 4, 3, 4)],
            vec![(4, 8, 0, 4)],
        ]
    );
    q.check_with_sps(&sps()).unwrap();
    // Explicit heights taller than the tile.
    let mut bad = p.clone();
    bad.pps_exp_slice_height_in_ctus_minus1[0] = vec![2, 1];
    assert!(
        err(&bad).contains("taller than their tile"),
        "{}",
        err(&bad)
    );
    // More slices in the tile than pps_num_slices_in_pic_minus1 allows.
    let mut bad = p.clone();
    bad.pps_num_slices_in_pic_minus1 = 1;
    bad.pps_num_exp_slices_in_tile[0] = 1;
    bad.pps_exp_slice_height_in_ctus_minus1[0] = vec![0];
    assert!(
        err(&bad).contains("exceed pps_num_slices_in_pic_minus1"),
        "{}",
        err(&bad)
    );
}

/// `pps_tile_idx_delta_val`: slices in any tile order; 0 and out-of-picture deltas are
/// errors.
#[test]
fn tile_idx_delta() {
    // 2x2 tiles of 4x2 CTBs, slices in the tile order 0, 2, 1, 3: the last slice is the
    // rest of the tile grid from its top-left tile (inferred size, as in FFmpeg), so it must
    // be the bottom-right tile here.
    let mut p = tiled(&[3], &[1]);
    p.pps_single_slice_per_subpic_flag = false;
    p.pps_num_slices_in_pic_minus1 = 3;
    p.pps_tile_idx_delta_present_flag = true;
    p.pps_slice_width_in_tiles_minus1 = vec![0; 4];
    p.pps_slice_height_in_tiles_minus1 = vec![0; 4];
    p.pps_num_exp_slices_in_tile = vec![0; 4];
    p.pps_exp_slice_height_in_ctus_minus1 = vec![vec![]; 4];
    p.pps_tile_idx_delta_val = vec![2, -1, 2, 0];
    let q = round_trip(&p).unwrap();
    let r = rects(&q);
    assert_eq!(r[0], vec![(0, 4, 0, 2)]);
    assert_eq!(r[1], vec![(0, 4, 2, 4)]);
    assert_eq!(r[2], vec![(4, 8, 0, 2)]);
    assert_eq!(r[3], vec![(4, 8, 2, 4)]);
    // Order 0, 3, 2, 1: the last slice from tile 1 covers tiles 1 and 3, overlapping slice 1.
    let mut late = p.clone();
    late.pps_tile_idx_delta_val = vec![3, -1, -1, 0];
    let q = round_trip(&late).unwrap();
    assert!(q
        .check_with_sps(&sps())
        .unwrap_err()
        .to_string()
        .contains("overlaps"));
    for (d, msg) in [(0, "is 0"), (4, "pps_tile_idx_delta_val"), (-1, "outside")] {
        let mut bad = p.clone();
        bad.pps_tile_idx_delta_val[0] = d;
        assert!(err(&bad).contains(msg), "delta {d}: {}", err(&bad));
    }
    // Two slices on one tile overlap: parses (syntax), rejected against the SPS.
    let mut overlap = p.clone();
    overlap.pps_tile_idx_delta_val = vec![3, -3, 3, 0];
    let q = round_trip(&overlap).unwrap();
    assert!(q
        .check_with_sps(&sps())
        .unwrap_err()
        .to_string()
        .contains("overlaps"));
}

/// The inferred `pps_slice_height_in_tiles_minus1` (equal to the previous slice's) of a slice
/// in a tile column > 0 without tile_idx_delta.
#[test]
fn inferred_slice_height() {
    // 2x2 tiles; slice 0 = tile column 0 both rows (height 2 tiles), slice 1 = tile 1 with the
    // inferred height 2, so both rows of column 1.
    let mut p = tiled(&[3], &[1]);
    p.pps_single_slice_per_subpic_flag = false;
    p.pps_num_slices_in_pic_minus1 = 1;
    p.pps_slice_width_in_tiles_minus1 = vec![0, 0];
    p.pps_slice_height_in_tiles_minus1 = vec![1, 1];
    p.pps_num_exp_slices_in_tile = vec![0; 2];
    p.pps_exp_slice_height_in_ctus_minus1 = vec![vec![]; 2];
    p.pps_tile_idx_delta_val = vec![0; 2];
    let q = round_trip(&p).unwrap();
    assert_eq!(
        rects(&q),
        vec![
            vec![(0, 4, 0, 2), (0, 4, 2, 4)],
            vec![(4, 8, 0, 2), (4, 8, 2, 4)],
        ]
    );
    assert_eq!(
        q.rect_slices[0].rects[0],
        CtbRect {
            x0: 0,
            x1: 4,
            y0: 0,
            y1: 2
        }
    );
}

/// Raster-scan slices: no rectangular slice layout, `pps_loop_filter_across_slices` present.
#[test]
fn raster_slices_have_no_rect_layout() {
    let mut p = tiled(&[3], &[1]);
    p.pps_rect_slice_flag = false;
    p.pps_single_slice_per_subpic_flag = false;
    p.pps_loop_filter_across_slices_enabled_flag = true;
    let q = round_trip(&p).unwrap();
    assert!(!q.pps_rect_slice_flag && q.pps_loop_filter_across_slices_enabled_flag);
    assert!(q.slices(&sps()).unwrap().is_empty());
}

/// Every 7.4.3.5 requirement between PPS and SPS: the value at the limit is accepted, one past
/// it is an error naming it.
#[test]
fn check_with_sps_limits() {
    let s = sps();
    let ok = |p: &Pps, s: &Sps| p.check_with_sps(s).unwrap();
    let bad = |p: &Pps, s: &Sps, msg: &str| {
        let e = p.check_with_sps(s).unwrap_err().to_string();
        assert!(e.contains(msg), "{msg}: {e}");
    };
    ok(&pps(), &s);
    let mut p = pps();
    p.pps_seq_parameter_set_id = 1;
    bad(&p, &s, "refers to SPS 1");
    // Size: the SPS maximum; with resolution change smaller multiples of 8 are fine.
    let mut p = pps();
    p.pps_pic_width_in_luma_samples = 264;
    bad(&p, &s, "pps_pic_width_in_luma_samples");
    p.pps_pic_width_in_luma_samples = 248;
    bad(&p, &s, "without sps_res_change_in_clvs_allowed_flag");
    let mut rc = s.clone();
    rc.sps_res_change_in_clvs_allowed_flag = true;
    ok(&p, &rc);
    p.pps_pic_width_in_luma_samples = 244;
    bad(&p, &rc, "not a multiple of 8");
    // Conformance window: not with the maximum size; must leave a picture (4:2:0: units of 2).
    let mut p = pps();
    p.pps_conformance_window_flag = true;
    p.pps_conf_win_right_offset = 1;
    bad(&p, &s, "with the SPS maximum picture size");
    p.pps_pic_width_in_luma_samples = 248;
    p.pps_conf_win_left_offset = 122;
    p.pps_conf_win_right_offset = 1;
    ok(&p, &rc);
    p.pps_conf_win_left_offset = 123;
    bad(&p, &rc, "leaves no picture");
    // Scaling window: needs resampling; -15 * w < 2 * (l + r) < w.
    let mut p = pps();
    p.pps_scaling_window_explicit_signalling_flag = true;
    bad(&p, &s, "sps_ref_pic_resampling_enabled_flag");
    let mut rs = s.clone();
    rs.sps_ref_pic_resampling_enabled_flag = true;
    p.pps_scaling_win_left_offset = 127;
    ok(&p, &rs);
    p.pps_scaling_win_left_offset = 128;
    bad(&p, &rs, "pps_scaling_win offsets");
    p.pps_scaling_win_left_offset = -1919;
    ok(&p, &rs);
    p.pps_scaling_win_left_offset = -1920;
    bad(&p, &rs, "pps_scaling_win offsets");
    // CTU size must match.
    let mut p = tiled(&[0], &[0]);
    p.pps_log2_ctu_size_minus5 = Some(1);
    bad(&p, &s, "differs from sps_log2_ctu_size_minus5");
    // init QP: -(26 + QpBdOffset) .. 37 (10-bit: -38).
    let mut p = pps();
    p.pps_init_qp_minus26 = -38;
    ok(&p, &s);
    p.pps_init_qp_minus26 = -39;
    bad(&p, &s, "pps_init_qp_minus26");
    p.pps_init_qp_minus26 = 37;
    ok(&p, &s);
    // Wraparound: needs the SPS flag; offset up to PicW/MinCb - CtbSize/MinCb - 2 = 64-8-2.
    let mut p = pps();
    p.pps_ref_wraparound_enabled_flag = true;
    bad(&p, &s, "wraparound is not allowed");
    let mut wr = s.clone();
    wr.sps_ref_wraparound_enabled_flag = true;
    p.pps_pic_width_minus_wraparound_offset = 54;
    ok(&p, &wr);
    p.pps_pic_width_minus_wraparound_offset = 55;
    bad(&p, &wr, "pps_pic_width_minus_wraparound_offset");
}

/// Subpicture id mapping between SPS and PPS (7.4.3.4/7.4.3.5).
#[test]
fn check_with_sps_subpic_ids() {
    let mut s = sps();
    s.sps_subpic_info_present_flag = true;
    s.sps_num_subpics_minus1 = 1;
    s.subpics = vec![
        SubpicLayout {
            width_minus1: 3,
            height_minus1: 3,
            ..SubpicLayout::default()
        },
        SubpicLayout {
            ctu_top_left_x: 4,
            width_minus1: 3,
            height_minus1: 3,
            ..SubpicLayout::default()
        },
    ];
    s.sps_subpic_id_len_minus1 = 2;
    s.sps_subpic_id_mapping_explicitly_signalled_flag = true;
    let mut p = tiled(&[3], &[3]);
    p.pps_subpic_id_mapping_present_flag = true;
    p.pps_num_subpics_minus1 = 1;
    p.pps_subpic_id_len_minus1 = 2;
    p.pps_subpic_id = vec![6, 1];
    let q = round_trip(&p).unwrap();
    q.check_with_sps(&s).unwrap();
    assert_eq!(q.subpic_id_val(&s), vec![6, 1]);
    // One slice per subpicture: each half.
    let l = q.slices(&s).unwrap();
    assert_eq!((l[0].subpic_idx, l[1].subpic_idx), (0, 1));
    let bad = |q: &Pps, s: &Sps, msg: &str| {
        let e = q.check_with_sps(s).unwrap_err().to_string();
        assert!(e.contains(msg), "{msg}: {e}");
    };
    let mut d = q.clone();
    d.pps_subpic_id = vec![5, 5];
    bad(&d, &s, "not unique");
    let mut d = q.clone();
    d.pps_num_subpics_minus1 = 0;
    bad(&d, &s, "differs from sps_num_subpics_minus1");
    let mut d = q.clone();
    d.pps_subpic_id_len_minus1 = 3;
    bad(&d, &s, "differs from sps_subpic_id_len_minus1");
    let mut d = q.clone();
    d.pps_subpic_id_mapping_present_flag = false;
    bad(&d, &s, "pps_subpic_id_mapping_present_flag is 0");
    let mut s2 = s.clone();
    s2.sps_subpic_id_mapping_present_flag = true;
    s2.sps_subpic_id = vec![0, 1];
    bad(&q, &s2, "does not leave the mapping to the PPS");
    // Too short ids for the count are a syntax error.
    let mut d = p.clone();
    d.pps_subpic_id_len_minus1 = 0;
    d.pps_num_subpics_minus1 = 2;
    d.pps_subpic_id = vec![0, 1, 0];
    assert!(err(&d).contains("too short"));
    // A slice crossing the subpicture boundary.
    let mut d = tiled(&[1], &[3]);
    d.pps_subpic_id_mapping_present_flag = true;
    d.pps_num_subpics_minus1 = 1;
    d.pps_subpic_id_len_minus1 = 2;
    d.pps_subpic_id = vec![6, 1];
    d.pps_single_slice_per_subpic_flag = false;
    d.pps_num_slices_in_pic_minus1 = 1;
    d.pps_slice_width_in_tiles_minus1 = vec![2, 0];
    d.pps_slice_height_in_tiles_minus1 = vec![0, 0];
    d.pps_num_exp_slices_in_tile = vec![0, 0];
    d.pps_exp_slice_height_in_ctus_minus1 = vec![vec![], vec![]];
    d.pps_tile_idx_delta_val = vec![0, 0];
    bad(&round_trip(&d).unwrap(), &s, "is not inside subpicture");
    // No partitioning with two subpictures.
    let mut d = pps();
    d.pps_subpic_id_mapping_present_flag = true;
    d.pps_subpic_id_len_minus1 = 2;
    d.pps_subpic_id = vec![6];
    bad(
        &round_trip(&d).unwrap(),
        &s,
        "differs from sps_num_subpics_minus1",
    );
}

/// The 7.4.3.5 requirements `check_with_sps_limits` leaves out: the height side of the size
/// and window checks, subpictures with a smaller picture, wraparound in a picture too narrow
/// for it, the PPS mapping where the SPS has none, and no partitioning with two subpictures.
#[test]
fn check_with_sps_remaining_requirements() {
    let s = sps();
    let ok = |p: &Pps, s: &Sps| p.check_with_sps(s).unwrap();
    let bad = |p: &Pps, s: &Sps, msg: &str| {
        let e = p.check_with_sps(s).unwrap_err().to_string();
        assert!(e.contains(msg), "{msg}: {e}");
    };
    let mut rc = s.clone();
    rc.sps_res_change_in_clvs_allowed_flag = true;
    // Height: a multiple of 8 below the maximum is fine with resolution change, 124 is not.
    let mut p = pps();
    p.pps_pic_height_in_luma_samples = 120;
    ok(&p, &rc);
    p.pps_pic_height_in_luma_samples = 124;
    bad(&p, &rc, "not a multiple of 8");
    // Subpictures need the SPS maximum size even with resolution change allowed.
    let mut sub = rc.clone();
    sub.sps_subpic_info_present_flag = true;
    ok(&pps(), &sub);
    p.pps_pic_height_in_luma_samples = 120;
    bad(&p, &sub, "below the SPS maximum with subpictures");
    // Conformance window, vertical (4:2:0: units of 2 rows): 2 * 59 < 120, 2 * 60 is not.
    let mut p = pps();
    p.pps_pic_height_in_luma_samples = 120;
    p.pps_conformance_window_flag = true;
    p.pps_conf_win_top_offset = 59;
    ok(&p, &rc);
    p.pps_conf_win_bottom_offset = 1;
    bad(&p, &rc, "leaves no picture");
    // Scaling window, vertical: -15 * 128 < 2 * (top + bottom) < 128.
    let mut rs = s.clone();
    rs.sps_ref_pic_resampling_enabled_flag = true;
    let mut p = pps();
    p.pps_scaling_window_explicit_signalling_flag = true;
    p.pps_scaling_win_top_offset = 63;
    ok(&p, &rs);
    p.pps_scaling_win_top_offset = 64;
    bad(&p, &rs, "pps_scaling_win offsets");
    p.pps_scaling_win_top_offset = -959;
    ok(&p, &rs);
    p.pps_scaling_win_bottom_offset = -1;
    bad(&p, &rs, "pps_scaling_win offsets");
    // Wraparound with the SPS flag: CtbSizeY / MinCbSizeY + 1 <= PicW / MinCbSizeY - 1, so
    // 32 / 4 + 1 = 9 <= 40 / 4 - 1 (offset range 0..=0), not 32 / 4 - 1.
    let mut wr = rc.clone();
    wr.sps_ref_wraparound_enabled_flag = true;
    let mut p = pps();
    p.pps_ref_wraparound_enabled_flag = true;
    p.pps_pic_width_in_luma_samples = 40;
    ok(&p, &wr);
    p.pps_pic_width_minus_wraparound_offset = 1;
    bad(&p, &wr, "pps_pic_width_minus_wraparound_offset");
    p.pps_pic_width_minus_wraparound_offset = 0;
    p.pps_pic_width_in_luma_samples = 32;
    bad(&p, &wr, "wraparound is not allowed");
    // A PPS mapping where the SPS does not signal one explicitly.
    let mut p = pps();
    p.pps_subpic_id_mapping_present_flag = true;
    bad(&p, &s, "does not leave the mapping to the PPS");
    // No picture partitioning with two subpictures (ids 0 and 1, implicit).
    let mut two = s.clone();
    two.sps_subpic_info_present_flag = true;
    two.sps_num_subpics_minus1 = 1;
    two.subpics = halves(false);
    bad(
        &pps(),
        &two,
        "pps_no_pic_partition_flag is 1 with more than one subpicture",
    );
}

/// Two subpictures of 8x4 CTBs: left and right halves, or (`rows`) top and bottom halves.
fn halves(rows: bool) -> Vec<SubpicLayout> {
    let half = |i: u32| SubpicLayout {
        ctu_top_left_x: if rows { 0 } else { 4 * i },
        ctu_top_left_y: if rows { 2 * i } else { 0 },
        width_minus1: if rows { 7 } else { 3 },
        height_minus1: if rows { 1 } else { 3 },
        ..SubpicLayout::default()
    };
    vec![half(0), half(1)]
}

fn rect(x0: u32, x1: u32, y0: u32, y1: u32) -> CtbRect {
    CtbRect { x0, x1, y0, y1 }
}

/// `Pps::slices` on rectangular slices the syntax cannot write (set directly): a slice past
/// the picture, CTBs in no slice, a slice starting in no subpicture or leaving its
/// subpicture to the left or above; subpictures listed right to left / bottom to top.
#[test]
fn slice_layout_requirements() {
    let mut s = sps();
    s.sps_num_subpics_minus1 = 1;
    let with = |rects: Vec<Vec<CtbRect>>| {
        let mut p = round_trip(&tiled(&[7], &[3])).unwrap();
        p.pps_single_slice_per_subpic_flag = false;
        p.rect_slices = rects
            .into_iter()
            .map(|r| RectSlice {
                top_left_tile_idx: 0,
                rects: r,
            })
            .collect();
        p
    };
    let err = |p: &Pps, s: &Sps| p.slices(s).unwrap_err().to_string();
    let mut one = sps();
    one.subpics[0].width_minus1 = 7;
    for r in [rect(0, 9, 0, 4), rect(0, 8, 0, 5)] {
        assert!(err(&with(vec![vec![r]]), &one).contains("reaches outside the picture"));
    }
    assert!(err(&with(vec![vec![rect(0, 4, 0, 4)]]), &one).contains("CTB (4, 0) is in no slice"));
    // Left/right halves listed right first: a slice at x 0 is in the second one.
    let mut lr = s.clone();
    lr.subpics = halves(false);
    lr.subpics.reverse();
    let ok = with(vec![vec![rect(0, 4, 0, 4)], vec![rect(4, 8, 0, 4)]]);
    let l = ok.slices(&lr).unwrap();
    assert_eq!((l[0].subpic_idx, l[1].subpic_idx), (1, 0));
    let left = with(vec![vec![rect(4, 8, 0, 4), rect(0, 4, 0, 4)]]);
    assert!(err(&left, &lr).contains("slice 0 is not inside subpicture 0"));
    // Top/bottom halves listed bottom first.
    let mut tb = s.clone();
    tb.subpics = halves(true);
    tb.subpics.reverse();
    let ok = with(vec![vec![rect(0, 8, 0, 2)], vec![rect(0, 8, 2, 4)]]);
    let l = ok.slices(&tb).unwrap();
    assert_eq!((l[0].subpic_idx, l[1].subpic_idx), (1, 0));
    let above = with(vec![vec![rect(0, 8, 2, 4), rect(0, 8, 0, 2)]]);
    assert!(err(&above, &tb).contains("slice 0 is not inside subpicture 0"));
    // Subpictures that leave the right half uncovered.
    let mut narrow = sps();
    narrow.subpics[0].width_minus1 = 3;
    assert!(err(&ok_cols(), &narrow).contains("slice 1 starts in no subpicture"));
}

/// Two column slices (4 CTBs wide) of [`slice_layout_requirements`]'s 8x4 picture.
fn ok_cols() -> Pps {
    let mut p = round_trip(&tiled(&[7], &[3])).unwrap();
    p.pps_single_slice_per_subpic_flag = false;
    p.rect_slices = vec![
        RectSlice {
            top_left_tile_idx: 0,
            rects: vec![rect(0, 4, 0, 4)],
        },
        RectSlice {
            top_left_tile_idx: 0,
            rects: vec![rect(4, 8, 0, 4)],
        },
    ];
    p
}

/// One slice per subpicture (6.5.1): a subpicture shorter than its tile is its own CTB rows;
/// one as tall as its tile row takes the whole tiles whose top-left CTB is in it.
#[test]
fn single_slice_per_subpicture_rows_and_tiles() {
    let mut s = sps();
    s.sps_subpic_info_present_flag = true;
    s.sps_num_subpics_minus1 = 1;
    s.subpics = halves(true);
    // One tile of 4 CTB rows: each subpicture is 2 rows of it.
    let p = round_trip(&tiled(&[7], &[3])).unwrap();
    assert_eq!(
        p.slices(&s)
            .unwrap()
            .iter()
            .map(|l| (l.subpic_idx, l.rects.clone()))
            .collect::<Vec<_>>(),
        vec![(0, vec![rect(0, 8, 0, 2)]), (1, vec![rect(0, 8, 2, 4)])]
    );
    // Tile rows of 2 CTBs, two tile columns: each subpicture is the two tiles of its row.
    let p = round_trip(&tiled(&[3], &[1])).unwrap();
    assert_eq!(
        p.slices(&s)
            .unwrap()
            .iter()
            .map(|l| l.rects.clone())
            .collect::<Vec<_>>(),
        vec![
            vec![rect(0, 4, 0, 2), rect(4, 8, 0, 2)],
            vec![rect(0, 4, 2, 4), rect(4, 8, 2, 4)]
        ]
    );
}

/// Level limits and tile index deltas of the PPS syntax: 30 columns x 34 rows of 1-CTB tiles
/// is more than the 990 tiles of an access unit (30 x 33 is not); a delta that lands past the
/// last tile.
#[test]
fn tile_count_limit_and_delta_past_the_last_tile() {
    let mut p = tiled(&[0], &[0]);
    p.pps_pic_width_in_luma_samples = 32 * 30;
    p.pps_pic_height_in_luma_samples = 32 * 33;
    assert_eq!(
        round_trip(&p)
            .unwrap()
            .tile_layout(&sps())
            .num_tiles_in_pic(),
        990
    );
    p.pps_pic_height_in_luma_samples = 32 * 34;
    assert!(
        err(&p).contains("NumTilesInPic 1020 exceeds 990"),
        "{}",
        err(&p)
    );
    // 2x2 tiles, slices at tiles 0 and 2, then a delta of 2 from tile 2.
    let mut p = tiled(&[3], &[1]);
    p.pps_single_slice_per_subpic_flag = false;
    p.pps_num_slices_in_pic_minus1 = 3;
    p.pps_tile_idx_delta_present_flag = true;
    p.pps_slice_width_in_tiles_minus1 = vec![0; 4];
    p.pps_slice_height_in_tiles_minus1 = vec![0; 4];
    p.pps_num_exp_slices_in_tile = vec![0; 4];
    p.pps_exp_slice_height_in_ctus_minus1 = vec![vec![]; 4];
    p.pps_tile_idx_delta_val = vec![2, 2, 0, 0];
    assert!(
        err(&p).contains("pps_tile_idx_delta_val[1] 2 moves outside the 4 tiles"),
        "{}",
        err(&p)
    );
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Any explicit tile grid that fits the picture: the bits round trip, the tiles tile the
    /// picture, and one slice per tile (in raster order) covers every CTB exactly once.
    #[test]
    fn tile_grids_round_trip(
        cols in prop::collection::vec(0u32..4, 1..4),
        rows in prop::collection::vec(0u32..2, 1..3),
    ) {
        let fits = |v: &[u32], n: u32| v.iter().map(|w| w + 1).sum::<u32>() <= n;
        prop_assume!(fits(&cols, 8) && fits(&rows, 4));
        let p = tiled(&cols, &rows);
        let q = round_trip(&p).unwrap();
        let t = q.tile_layout(&sps());
        prop_assert_eq!(&t.col_width_val, &tile_sizes(&cols, 8));
        prop_assert_eq!(&t.row_height_val, &tile_sizes(&rows, 4));
        let n = t.num_tiles_in_pic();
        let mut s = q.clone();
        s.pps_single_slice_per_subpic_flag = false;
        s.pps_num_slices_in_pic_minus1 = n - 1;
        s.pps_slice_width_in_tiles_minus1 = vec![0; n as usize];
        s.pps_slice_height_in_tiles_minus1 = vec![0; n as usize];
        s.pps_num_exp_slices_in_tile = vec![0; n as usize];
        s.pps_exp_slice_height_in_ctus_minus1 = vec![vec![]; n as usize];
        s.pps_tile_idx_delta_val = vec![0; n as usize];
        s.pps_loop_filter_across_slices_enabled_flag = n > 1;
        let s = round_trip(&s).unwrap();
        let layout = s.slices(&sps()).unwrap();
        prop_assert_eq!(layout.len() as u32, n);
        let mut all: Vec<u32> = layout.iter().flat_map(|l| l.ctb_addrs(8)).collect();
        all.sort_unstable();
        prop_assert_eq!(all, (0..32).collect::<Vec<_>>());
    }

    /// Arbitrary bytes: an error or a PPS, never a panic.
    #[test]
    fn arbitrary_bytes(data in prop::collection::vec(any::<u8>(), 0..64)) {
        if let Ok(p) = parse_pps(&data) {
            let _ = p.check_with_sps(&sps());
        }
    }
}
