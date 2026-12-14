//! Model test of every above/left footprint writer and the plain readers over them: a random
//! sequence of writes (footprints that run past the strips included) against a model that keeps
//! one `Vec` per strip and clips each write to it, compared strip by strip after every write.

use super::*;
use crate::tile::context::tables::{INTRA_MODE_CONTEXT, PARTITION_CTX_TABLE};
use proptest::prelude::*;

/// Every above/left strip a footprint writer touches, in a fixed order, as `i64`s (palette colour
/// sets folded to one number).
fn strips(c: &TileContext) -> Vec<Vec<i64>> {
    fn n<T: Copy + Into<i64>>(v: &[T]) -> Vec<i64> {
        v.iter().map(|&x| x.into()).collect()
    }
    fn b(v: &[bool]) -> Vec<i64> {
        v.iter().map(|&x| i64::from(x)).collect()
    }
    fn colors(v: &[[u16; 8]]) -> Vec<i64> {
        v.iter()
            .map(|c| c.iter().fold(0i64, |h, &x| h * 31 + i64::from(x)))
            .collect()
    }
    vec![
        b(&c.above_skip),
        b(&c.left_skip),
        b(&c.above_skip_mode),
        b(&c.left_skip_mode),
        n(&c.above_mode),
        n(&c.left_mode),
        n(&c.above_partition),
        n(&c.left_partition),
        b(&c.above_ref_intra),
        b(&c.left_ref_intra),
        b(&c.above_ref_comp),
        b(&c.left_ref_comp),
        n(&c.above_ref0),
        n(&c.left_ref0),
        n(&c.above_ref1),
        n(&c.left_ref1),
        n(&c.above_comp_type),
        n(&c.left_comp_type),
        n(&c.above_filter[0]),
        n(&c.left_filter[0]),
        n(&c.above_filter[1]),
        n(&c.left_filter[1]),
        n(&c.above_var_tx),
        n(&c.left_var_tx),
        b(&c.above_seg_pred),
        b(&c.left_seg_pred),
        n(&c.above_pal_sz[0]),
        n(&c.left_pal_sz[0]),
        n(&c.above_pal_sz[1]),
        n(&c.left_pal_sz[1]),
        colors(&c.above_pal_colors[0]),
        colors(&c.left_pal_colors[0]),
        colors(&c.above_pal_colors[1]),
        colors(&c.left_pal_colors[1]),
        colors(&c.above_pal_colors[2]),
        colors(&c.left_pal_colors[2]),
    ]
}

/// Index of the above strip of each family in `strips` (the left one follows it).
const SKIP: usize = 0;
const SKIP_MODE: usize = 2;
const MODE: usize = 4;
const PARTITION: usize = 6;
const REF_INTRA: usize = 8;
const REF_COMP: usize = 10;
const REF0: usize = 12;
const REF1: usize = 14;
const COMP_TYPE: usize = 16;
const FILTER: usize = 18; // + 2 * dir
const VAR_TX: usize = 22;
const SEG_PRED: usize = 24;
const PAL_SZ: usize = 26; // + 2 * plane
const PAL_COLORS: usize = 30; // + 2 * plane

/// The model's write: `above[x..x+w]` and `left[y..y+h]`, clipped to each strip.
fn fill(model: &mut [Vec<i64>], family: usize, (x, y, w, h): (u32, u32, u32, u32), v: (i64, i64)) {
    for (strip, start, len, value) in [(family, x, w, v.0), (family + 1, y, h, v.1)] {
        let s = &mut model[strip];
        for i in start..(start + len).min(s.len() as u32) {
            s[i as usize] = value;
        }
    }
}

#[derive(Debug, Clone)]
struct Write {
    kind: u8,
    rect: (u32, u32, u32, u32),
    value: u8,
    plane: usize,
}

fn write() -> impl Strategy<Value = Write> {
    (
        0u8..13,
        0u32..48,
        0u32..48,
        0u32..40,
        0u32..40,
        any::<u8>(),
        0usize..4,
    )
        .prop_map(|(kind, x, y, w, h, value, plane)| Write {
            kind,
            rect: (x, y, w, h),
            value,
            plane,
        })
}

/// Applies `w` to the context and to the model the same way.
fn apply(c: &mut TileContext, m: &mut [Vec<i64>], w: &Write) {
    let (x, y, wd, ht) = w.rect;
    let flag = w.value & 1 == 1;
    let both = |v: i64| (v, v);
    match w.kind {
        0 => {
            c.set_skip(x, y, wd, ht, flag);
            fill(m, SKIP, w.rect, both(i64::from(flag)));
        }
        1 => {
            c.set_skip_mode(x, y, wd, ht, flag);
            fill(m, SKIP_MODE, w.rect, both(i64::from(flag)));
        }
        2 => {
            let mode = w.value % 13;
            c.set_mode(x, y, wd, ht, mode);
            fill(m, MODE, w.rect, both(i64::from(mode)));
        }
        3 => {
            c.set_seg_pred(x, y, wd, ht, flag);
            fill(m, SEG_PRED, w.rect, both(i64::from(flag)));
        }
        4 => {
            c.set_intra_flag(x, y, wd, ht, flag);
            fill(m, REF_INTRA, w.rect, both(i64::from(flag)));
        }
        5 => {
            let (comp, ref0, ref1) = (
                w.value & 2 != 0,
                (w.value % 7) as i8,
                (w.value % 5) as i8 - 1,
            );
            c.set_ref_frames(x, y, wd, ht, flag, comp, ref0, ref1);
            fill(m, REF_INTRA, w.rect, both(i64::from(flag)));
            fill(m, REF_COMP, w.rect, both(i64::from(comp)));
            fill(m, REF0, w.rect, both(i64::from(ref0)));
            fill(m, REF1, w.rect, both(i64::from(ref1)));
        }
        6 => {
            c.set_comp_type(x, y, wd, ht, w.value);
            fill(m, COMP_TYPE, w.rect, both(i64::from(w.value)));
        }
        7 => {
            c.set_filter(x, y, wd, ht, w.plane, w.value);
            let dir = w.plane.min(1);
            fill(m, FILTER + 2 * dir, w.rect, both(i64::from(w.value)));
        }
        8 => {
            let (wc, hc) = (w.value % 5, (w.value / 5) % 5);
            c.set_var_tx_class(x, y, wd, ht, wc, hc);
            fill(m, VAR_TX, w.rect, (i64::from(wc), i64::from(hc)));
        }
        9 => {
            c.set_pal_size(w.plane, x, y, wd, ht, w.value);
            fill(
                m,
                PAL_SZ + 2 * w.plane.min(1),
                w.rect,
                both(i64::from(w.value)),
            );
        }
        10 => {
            let colors = std::array::from_fn(|i| u16::from(w.value) * (i as u16 + 1));
            c.set_pal_colors(w.plane, x, y, wd, ht, colors);
            let folded = colors.iter().fold(0i64, |h, &v| h * 31 + i64::from(v));
            fill(m, PAL_COLORS + 2 * w.plane.min(2), w.rect, both(folded));
        }
        11 => {
            // 8x8 units, `hsz8` wide and tall, at a level and a partition valid there.
            let bl = w.value % 5;
            let symbol = if bl == 4 {
                w.value % 4
            } else {
                [0, 1, 2, 4, 5, 6, 7][(w.value % 7) as usize]
            };
            let symbol = if bl == 0 && symbol > 7 { 0 } else { symbol };
            let hsz8 = 1 + wd % 16;
            c.set_partition(x, y, hsz8, bl, symbol);
            let v = |dir: usize| i64::from(PARTITION_CTX_TABLE[dir][bl as usize][symbol as usize]);
            fill(m, PARTITION, (x, y, hsz8, hsz8), (v(0), v(1)));
        }
        _ => {
            c.start_superblock_row();
            // Every left strip back to its `new` value.
            let fresh = strips(&TileContext::new(1, m[1].len() as u32));
            for family in (0..m.len()).step_by(2) {
                let len = m[family + 1].len();
                m[family + 1] = vec![fresh[family + 1][0]; len];
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn footprint_writes_match_a_clipped_model(
        (w4, h4) in (0u32..36, 0u32..36),
        writes in proptest::collection::vec(write(), 1..40),
    ) {
        let mut c = TileContext::new(w4, h4);
        let mut model = strips(&c);
        for (i, w) in writes.iter().enumerate() {
            apply(&mut c, &mut model, w);
            prop_assert_eq!(&strips(&c), &model, "after write {}: {:?}", i, w);
            // The readers that are a plain look-up of one cell (or the sum of two).
            for (x, y) in [(w.rect.0, w.rect.1), (0, 0), (w4, h4), (w4 + 3, 1), (1, h4 + 3)] {
                let at = |strip: usize, i: u32, default: i64| {
                    model[strip].get(i as usize).copied().unwrap_or(default)
                };
                let pair = |family: usize| (at(family, x, 0) + at(family + 1, y, 0)) as u8;
                prop_assert_eq!(c.skip_context(x, y), pair(SKIP));
                prop_assert_eq!(c.skip_mode_context(x, y), pair(SKIP_MODE));
                prop_assert_eq!(c.seg_pred_context(x, y), pair(SEG_PRED));
                let class = |v: i64| INTRA_MODE_CONTEXT[v as usize];
                prop_assert_eq!(
                    c.intra_mode_context(x, y),
                    (class(at(MODE, x, 0)), class(at(MODE + 1, y, 0)))
                );
                prop_assert_eq!(c.above_is_intra(x), at(REF_INTRA, x, 1) == 1);
                prop_assert_eq!(c.left_is_intra(y), at(REF_INTRA + 1, y, 1) == 1);
                for plane in 0..4usize {
                    let (sz, col) = (PAL_SZ + 2 * plane.min(1), PAL_COLORS + 2 * plane.min(2));
                    let (colors, count) = c.pal_above(plane, plane, x);
                    let folded = colors.iter().fold(0i64, |h, &v| h * 31 + i64::from(v));
                    prop_assert_eq!((folded, i64::from(count)), (at(col, x, 0), at(sz, x, 0)));
                    let (colors, count) = c.pal_left(plane, plane, y);
                    let folded = colors.iter().fold(0i64, |h, &v| h * 31 + i64::from(v));
                    prop_assert_eq!((folded, i64::from(count)), (at(col + 1, y, 0), at(sz + 1, y, 0)));
                }
            }
        }
    }
}

/// `drl_bit`'s context (spec 7.10.2.14 `DrlCtxStack` / dav1d `get_drl_context`) from the two
/// weights it compares, for both stack kinds and every index including those past the stack.
#[test]
fn drl_context_reads_the_two_weights_at_and_after_the_index() {
    use crate::tile::context::drl::{
        get_compound_drl_context, get_drl_context, CompoundMvStackEntry, MvStackEntry,
    };
    let spec = |w0: i32, w1: i32| match (w0 >= 640, w1 >= 640) {
        (true, true) => 0,
        (true, false) => 1,
        (false, false) => 2,
        (false, true) => 0,
    };
    let weights = [0, 1, 639, 640, 2000, 641, 640, 639];
    let single: [MvStackEntry; 8] = std::array::from_fn(|i| MvStackEntry {
        weight: weights[i],
        ..Default::default()
    });
    let compound: [CompoundMvStackEntry; 8] = std::array::from_fn(|i| CompoundMvStackEntry {
        weight: weights[i],
        ..Default::default()
    });
    for idx in 0..12 {
        let want = spec(weights[idx.min(7)], weights[(idx + 1).min(7)]);
        assert_eq!(get_drl_context(&single, idx), want, "single idx {idx}");
        assert_eq!(
            get_compound_drl_context(&compound, idx),
            want,
            "compound idx {idx}"
        );
    }
}
