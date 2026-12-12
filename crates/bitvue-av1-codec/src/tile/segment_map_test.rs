use super::*;
use proptest::prelude::*;

fn map_of(mi_cols: u32, mi_rows: u32, ids: &[u8]) -> SegmentMap {
    assert_eq!(ids.len(), (mi_cols * mi_rows) as usize);
    SegmentMap {
        mi_cols,
        mi_rows,
        ids: ids.to_vec(),
    }
}

fn unit(x: u32, y: u32, width: u32, height: u32, segment_id: u8) -> CodingUnit {
    let mut cu = CodingUnit::new(x, y, width, height);
    cu.segment_id = segment_id;
    cu
}

/// spec 5.11.21 `get_segment_id()`, as written (`PrevSegmentIds[row][col]`, zeros when absent).
fn spec_get_segment_id(
    prev: Option<&[Vec<u8>]>,
    (mi_col, mi_row): (u32, u32),
    (bw4, bh4): (u32, u32),
    (mi_cols, mi_rows): (u32, u32),
) -> u8 {
    let x_mis = (i64::from(mi_cols) - i64::from(mi_col)).min(i64::from(bw4));
    let y_mis = (i64::from(mi_rows) - i64::from(mi_row)).min(i64::from(bh4));
    let mut seg = 7;
    for y in 0..y_mis.max(0) {
        for x in 0..x_mis.max(0) {
            let v = prev.map_or(0, |rows| {
                rows[(i64::from(mi_row) + y) as usize][(i64::from(mi_col) + x) as usize]
            });
            seg = seg.min(v);
        }
    }
    seg
}

// ---- SegmentMap -------------------------------------------------------------------------

#[test]
fn zeros_is_all_zero_and_get_is_none_outside() {
    let map = SegmentMap::zeros(3, 2);
    assert_eq!((map.mi_cols(), map.mi_rows()), (3, 2));
    for (c, r) in [(0, 0), (2, 0), (0, 1), (2, 1)] {
        assert_eq!(map.get(c, r), Some(0));
    }
    assert_eq!(map.get(3, 0), None, "one column past the end");
    assert_eq!(map.get(0, 2), None, "one row past the end");
    assert_eq!(map.get(u32::MAX, u32::MAX), None);
    assert_eq!(SegmentMap::zeros(0, 0).get(0, 0), None);
}

#[test]
fn from_units_writes_each_block_over_its_4x4_units_in_decode_order() {
    // 16x8 pixels = 4x2 units. A 8x8 block in segment 3, then two 4x4 blocks, then a 4x8 block.
    let units = [
        unit(0, 0, 8, 8, 3),
        unit(8, 0, 4, 4, 5),
        unit(12, 0, 4, 4, 1),
        unit(8, 4, 4, 4, 6),
    ];
    let map = SegmentMap::from_units(&units, 4, 2);
    assert_eq!(map, map_of(4, 2, &[3, 3, 5, 1, 3, 3, 6, 0]));
    // A later block over the same units replaces the earlier id.
    let map = SegmentMap::from_units(&[unit(0, 0, 16, 8, 2), unit(4, 4, 4, 4, 7)], 4, 2);
    assert_eq!(map, map_of(4, 2, &[2, 2, 2, 2, 2, 7, 2, 2]));
}

#[test]
fn from_units_clips_a_block_that_hangs_over_the_frame_edge() {
    // 3x3 units (a 12x12 frame); a 64x64 block at the origin covers it all, a block starting
    // outside writes nothing, and nothing wraps into the next row.
    let map = SegmentMap::from_units(&[unit(0, 0, 64, 64, 4)], 3, 3);
    assert_eq!(map, map_of(3, 3, &[4; 9]));
    let map = SegmentMap::from_units(&[unit(8, 0, 16, 4, 6), unit(12, 12, 8, 8, 5)], 3, 3);
    assert_eq!(map, map_of(3, 3, &[0, 0, 6, 0, 0, 0, 0, 0, 0]));
}

#[test]
fn from_units_of_a_partial_decode_leaves_the_rest_zero() {
    let map = SegmentMap::from_units(&[unit(0, 0, 4, 4, 7)], 2, 2);
    assert_eq!(map, map_of(2, 2, &[7, 0, 0, 0]));
    assert_eq!(SegmentMap::from_units(&[], 2, 2), SegmentMap::zeros(2, 2));
}

#[test]
fn from_units_rounds_a_sub_4x4_dimension_up_to_one_unit() {
    // A 4x16 block (one unit wide) and a 2-pixel extent (never real, still one unit).
    let map = SegmentMap::from_units(&[unit(4, 0, 4, 16, 2), unit(0, 0, 2, 2, 1)], 2, 4);
    assert_eq!(map, map_of(2, 4, &[1, 2, 0, 2, 0, 2, 0, 2]));
}

// ---- get_segment_id ---------------------------------------------------------------------

#[test]
fn the_prediction_is_the_smallest_id_under_the_block() {
    #[rustfmt::skip]
    let map = map_of(4, 4, &[
        5, 6, 7, 7,
        6, 3, 7, 2,
        7, 7, 4, 4,
        7, 7, 4, 1,
    ]);
    assert_eq!(get_segment_id(Some(&map), (0, 0), (2, 2), (4, 4)), 3);
    assert_eq!(get_segment_id(Some(&map), (2, 0), (2, 2), (4, 4)), 2);
    assert_eq!(get_segment_id(Some(&map), (0, 2), (2, 2), (4, 4)), 7);
    assert_eq!(get_segment_id(Some(&map), (2, 2), (2, 2), (4, 4)), 1);
    assert_eq!(get_segment_id(Some(&map), (0, 0), (4, 4), (4, 4)), 1);
    assert_eq!(get_segment_id(Some(&map), (0, 0), (1, 1), (4, 4)), 5);
    // A 1x4 column and a 4x1 row.
    assert_eq!(get_segment_id(Some(&map), (2, 0), (1, 4), (4, 4)), 4);
    assert_eq!(get_segment_id(Some(&map), (0, 2), (4, 1), (4, 4)), 4);
}

#[test]
fn only_the_part_of_the_block_inside_the_frame_counts() {
    // The 0s sit outside the 3x3 frame region the block can see; a block hanging over the edge
    // must not read them (and must not wrap into the next row).
    #[rustfmt::skip]
    let map = map_of(3, 3, &[
        6, 6, 5,
        6, 4, 6,
        3, 6, 6,
    ]);
    // A 4x4-unit block at (1,1) of a 3x3 frame sees (1..3, 1..3): min 4.
    assert_eq!(get_segment_id(Some(&map), (1, 1), (4, 4), (3, 3)), 4);
    // At (2,0), 2 wide: only column 2 -> min(5, 6, 6) = 5, not row 1's leading 6/4 or row 2's 3.
    assert_eq!(get_segment_id(Some(&map), (2, 0), (2, 4), (3, 3)), 5);
    // At (0,2), 4 tall: only row 2 -> 3.
    assert_eq!(get_segment_id(Some(&map), (0, 2), (2, 4), (3, 3)), 3);
}

#[test]
fn without_a_map_the_prediction_is_zero_and_an_empty_region_is_seven() {
    assert_eq!(get_segment_id(None, (0, 0), (16, 16), (4, 4)), 0);
    assert_eq!(get_segment_id(None, (3, 3), (1, 1), (4, 4)), 0);
    // spec: `seg = 7` and no unit to look at (a block starting at or past the frame edge).
    let map = SegmentMap::zeros(4, 4);
    assert_eq!(get_segment_id(Some(&map), (4, 0), (2, 2), (4, 4)), 7);
    assert_eq!(get_segment_id(None, (0, 4), (2, 2), (4, 4)), 7);
    assert_eq!(get_segment_id(None, (0, 0), (0, 0), (4, 4)), 7);
}

proptest! {
    /// Against the spec text: any map, any block position and size (including ones past the
    /// frame edge).
    #[test]
    fn get_segment_id_matches_the_spec(
        cols in 1u32..12,
        rows in 1u32..12,
        seed in any::<u64>(),
        col in 0u32..14,
        row in 0u32..14,
        bw4 in prop::sample::select(vec![1u32, 2, 4, 8, 16, 32]),
        bh4 in prop::sample::select(vec![1u32, 2, 4, 8, 16, 32]),
        have_map in any::<bool>(),
    ) {
        let mut x = seed | 1;
        let ids: Vec<u8> = (0..cols * rows)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x % 8) as u8
            })
            .collect();
        let map = map_of(cols, rows, &ids);
        let grid: Vec<Vec<u8>> = ids.chunks(cols as usize).map(<[u8]>::to_vec).collect();
        let got = get_segment_id(have_map.then_some(&map), (col, row), (bw4, bh4), (cols, rows));
        let want = spec_get_segment_id(
            have_map.then_some(grid.as_slice()),
            (col, row),
            (bw4, bh4),
            (cols, rows),
        );
        prop_assert_eq!(got, want);
    }

    /// `from_units` then `get_segment_id` over one block's own footprint gives that block's id
    /// when it was the last to cover it.
    #[test]
    fn a_block_predicts_its_own_id_from_its_own_map(
        x4 in 0u32..8, y4 in 0u32..8, w in 1u32..5, h in 1u32..5, id in 0u8..8,
    ) {
        let units = [unit(0, 0, 64, 64, 7), unit(x4 * 4, y4 * 4, w * 4, h * 4, id)];
        let map = SegmentMap::from_units(&units, 8, 8);
        prop_assert_eq!(get_segment_id(Some(&map), (x4, y4), (w, h), (8, 8)), id);
    }
}

// ---- load_previous_segment_ids ----------------------------------------------------------

#[test]
fn the_saved_map_is_loaded_only_with_segmentation_on_and_the_same_size() {
    let saved = Arc::new(map_of(2, 2, &[1, 2, 3, 4]));
    let loaded = load_previous_segment_ids(Some(&saved), true, (2, 2)).unwrap();
    assert!(Arc::ptr_eq(&loaded, &saved));
    assert_eq!(load_previous_segment_ids(Some(&saved), false, (2, 2)), None);
    // RefMiCols or RefMiRows different: zeros.
    assert_eq!(load_previous_segment_ids(Some(&saved), true, (4, 2)), None);
    assert_eq!(load_previous_segment_ids(Some(&saved), true, (2, 4)), None);
    assert_eq!(load_previous_segment_ids(Some(&saved), true, (2, 1)), None);
    assert_eq!(load_previous_segment_ids(Some(&saved), true, (1, 2)), None);
    assert_eq!(load_previous_segment_ids(None, true, (2, 2)), None);
}

// ---- saved_segment_ids ------------------------------------------------------------------

#[test]
fn a_frame_saves_zeros_without_segmentation() {
    let prev = Arc::new(map_of(2, 1, &[3, 4]));
    let units = [unit(0, 0, 8, 4, 5)];
    assert_eq!(
        saved_segment_ids(false, true, Some(&prev), &units, (2, 1)),
        None
    );
    assert_eq!(
        saved_segment_ids(false, false, Some(&prev), &units, (2, 1)),
        None
    );
}

#[test]
fn a_frame_without_update_map_saves_the_previous_map_not_the_block_minimums() {
    // spec 7.4 step 7: SegmentIds = PrevSegmentIds. The block's own id is the minimum (3), the
    // saved map keeps both units.
    let prev = Arc::new(map_of(2, 1, &[3, 4]));
    let units = [unit(0, 0, 8, 4, 3)];
    let saved = saved_segment_ids(true, false, Some(&prev), &units, (2, 1)).unwrap();
    assert!(Arc::ptr_eq(&saved, &prev));
    // And with no previous map, zeros.
    assert_eq!(saved_segment_ids(true, false, None, &units, (2, 1)), None);
}

#[test]
fn a_frame_with_update_map_saves_what_its_blocks_wrote() {
    let prev = Arc::new(map_of(2, 1, &[3, 4]));
    let units = [unit(0, 0, 4, 4, 6), unit(4, 0, 4, 4, 1)];
    assert_eq!(
        saved_segment_ids(true, true, Some(&prev), &units, (2, 1)).as_deref(),
        Some(&map_of(2, 1, &[6, 1]))
    );
}
