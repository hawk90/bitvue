//! Unit tests for the CDF tables and accessors.

use super::defaults::{binary_ctx_cdf, multi_ctx_cdf, to_descending};
use super::*;

#[test]
fn test_partition_cdf_uniform() {
    let cdf = PartitionCdf::uniform(4);
    assert_eq!(cdf.num_symbols, 4);
    assert_eq!(cdf.cdf.len(), 5);
    assert_eq!(cdf.cdf[0], 0);
    assert_eq!(cdf.cdf[4], CDF_SCALE);

    // Check uniform distribution
    assert_eq!(cdf.cdf[1], 8192); // 1/4
    assert_eq!(cdf.cdf[2], 16384); // 2/4
    assert_eq!(cdf.cdf[3], 24576); // 3/4

    // A remainder goes one sample each to the symbols after the first.
    assert_eq!(PartitionCdf::uniform(3).cdf, [0, 10922, 21845, CDF_SCALE]);
    assert_eq!(
        PartitionCdf::uniform(7).cdf,
        [0, 4681, 9363, 14044, 18725, 23406, 28087, CDF_SCALE]
    );
    assert_eq!(PartitionCdf::uniform(1).cdf, [0, CDF_SCALE]);
}

#[test]
fn test_partition_cdf_biased() {
    let cdf = PartitionCdf::biased_none(4);
    assert_eq!(cdf.num_symbols, 4);
    assert_eq!(cdf.as_slice(), &[0, 19660, 22937, 26214, CDF_SCALE]);
    // The 4x4 alphabet is NONE alone.
    assert_eq!(PartitionCdf::biased_none(1).as_slice(), &[0, CDF_SCALE]);
}

#[test]
fn test_cdf_context_creation() {
    let context = CdfContext::new();

    // Check we have CDFs for all block sizes
    assert_eq!(context.partition_cdfs.len(), 6); // log2(4) to log2(128)
}

#[test]
fn test_cdf_context_get_partition() {
    let mut context = CdfContext::new();

    // 4x4 block (log2 = 2): trivial 1-symbol placeholder, never actually read
    let cdf_4x4 = context.get_partition_cdf_mut(2, 0);
    assert_eq!(cdf_4x4.len(), 2); // 1 symbol + count slot

    // 8x8 block (log2 = 3): 4 real symbols (NONE/HORZ/VERT/SPLIT only)
    let cdf_8x8 = context.get_partition_cdf_mut(3, 0);
    assert_eq!(cdf_8x8.len(), 5); // 4 symbols + count slot

    // 16x16 block (log2 = 4): 10 real symbols
    let cdf_16x16 = context.get_partition_cdf_mut(4, 0);
    assert_eq!(cdf_16x16.len(), 11); // 10 symbols + count slot

    // 128x128 block (log2 = 7): only 8 real symbols (no HORZ_4/VERT_4)
    let cdf_128x128 = context.get_partition_cdf_mut(7, 0);
    assert_eq!(cdf_128x128.len(), 9); // 8 symbols + count slot

    // Every context (0..=3) is independently addressable.
    for ctx in 0..4 {
        let cdf = context.get_partition_cdf_mut(4, ctx);
        assert_eq!(
            cdf.len(),
            11,
            "context {ctx} should have the same alphabet size"
        );
    }
}

#[test]
fn test_cdf_scale() {
    assert_eq!(CDF_SCALE, 32768);
    assert_eq!(CDF_SCALE, 1 << 15);
}

#[test]
fn test_split_or_horz_vert_prob_8x8_no_tail_term() {
    // 8x8/ctx0 real literal: [13636, 7258, 2376, 0, 0] (indices 4..8 don't exist for this
    // 4-symbol alphabet -- HorzA/HorzB/Horz4/VertA/VertB all treated as 0).
    let mut context = CdfContext::new();
    let cdf = context.get_partition_cdf_mut(3, 0);
    assert_eq!(split_or_horz_prob(cdf), 7258); // cdf[1] - 0 + 0
    assert_eq!(split_or_vert_prob(cdf), 8754); // cdf[0] - cdf[1] + cdf[2] - 0
}

#[test]
fn test_split_or_horz_vert_prob_16x16_includes_tail_term() {
    // 16x16/ctx0 real literal (10-symbol alphabet, has Horz4/Vert4):
    // [17171, 11839, 8197, 6062, 5104, 3947, 3167, 2197, 866, 0, 0]
    let mut context = CdfContext::new();
    let cdf = context.get_partition_cdf_mut(4, 0);
    assert_eq!(split_or_horz_prob(cdf), 9351); // 11839 - 5104 + 3947 + (866 - 2197)
    assert_eq!(split_or_vert_prob(cdf), 11693); // 17171-11839+8197-3167 + (2197-866)
}

#[test]
fn test_split_or_horz_vert_prob_128x128_omits_tail_term() {
    // 128x128/ctx0 real literal (8-symbol alphabet, no Horz4/Vert4 at all -- unlike 8x8, the
    // real VertB/HorzB entries here are nonzero, so an unguarded read would wrongly include
    // them in the tail term; the explicit `cdf.len() >= 11` check must skip it instead of
    // relying on padding-as-zero (see `split_or_horz_prob`'s doc).
    let mut context = CdfContext::new();
    let cdf = context.get_partition_cdf_mut(7, 0);
    assert_eq!(cdf, &[4869, 4549, 4239, 284, 229, 149, 129, 0, 0]);
    assert_eq!(split_or_horz_prob(cdf), 4549 - 229 + 149); // no tail term
    assert_eq!(split_or_vert_prob(cdf), 4869 - 4549 + 4239 - 129); // no tail term
}

#[test]
fn test_mv_joint_cdf_spec_compliant() {
    let mut context = CdfContext::new();
    let cdf = context.get_mv_joint_cdf_mut();

    // Verify length: 4 symbols + adaptation count = 5 values
    assert_eq!(cdf.len(), 5);

    assert_eq!(cdf[3], 0, "last real entry should be 0");
    assert_eq!(cdf[4], 0, "adaptation count should start at 0");

    for i in 1..cdf.len() - 1 {
        assert!(
            cdf[i] <= cdf[i - 1],
            "CDF should be monotonically non-increasing at index {}",
            i
        );
    }

    // Verify spec-compliant values from rav1d (same conversion as mv_class above).
    assert_eq!(cdf[0], 28672, "MV_JOINT_ZERO descending threshold");
    assert_eq!(cdf[1], 21504, "MV_JOINT_HNZVZ descending threshold");
    assert_eq!(cdf[2], 13440, "MV_JOINT_HZVNZ descending threshold");
}

#[test]
fn test_to_descending_round_trips_ascending_shape() {
    // A well-formed ascending CDF (cdf[0]=0..cdf[n]=CDF_SCALE) converts into a descending one
    // of the same length (last real entry 0, trailing count slot 0), and back.
    for ascending in [
        vec![0u16, 8192, 16384, 24576, CDF_SCALE],
        vec![0, CDF_SCALE],
        vec![0, 0, 1, CDF_SCALE - 1, CDF_SCALE],
    ] {
        let descending = to_descending(&ascending);
        assert_eq!(descending.len(), ascending.len());
        assert_eq!(descending[descending.len() - 1], 0, "count slot");
        let mut back = vec![0];
        back.extend(
            descending[..descending.len() - 1]
                .iter()
                .map(|d| CDF_SCALE - d),
        );
        assert_eq!(back, ascending);
    }
    assert_eq!(
        to_descending(&[0, 8192, 16384, 24576, CDF_SCALE]),
        [24576, 16384, 8192, 0, 0]
    );
}

/// Non-degenerate check that `new_with_qcat`'s 4 match arms actually hold 4 *different* sets
/// of literals per field -- guards against the failure mode of this port that would be
/// hardest to catch any other way: accidentally copy-pasting bucket 0's numbers into the
/// 1/2/3 arms (still compiles, still produces valid CDFs, still passes every shape/self-check
/// gate the generator script ran -- only a direct value comparison across buckets catches
/// it). Samples one field per distinct shape family (`txb_skip`/`dc_sign`/`eob_bin_16`
/// 2D-plane/`coeff_base_eob`/`coeff_base`/`coeff_br`, plus their `_chroma` siblings) rather
/// than all 26, since a copy-paste bug would essentially never affect only a handful of the
/// 26 fields while sparing the rest (they were all generated by the same script, from the
/// same per-field extraction rule).
#[test]
fn new_with_qcat_buckets_hold_real_distinct_values() {
    let c0 = CdfContext::new_with_qcat(0);
    let c1 = CdfContext::new_with_qcat(1);
    let c2 = CdfContext::new_with_qcat(2);
    let c3 = CdfContext::new_with_qcat(3);

    // Every pairwise combination must differ for each sampled field -- not just "0 != 3"
    // (which alone wouldn't catch e.g. 1 and 2 being accidental duplicates of each other).
    macro_rules! assert_all_buckets_differ {
        ($field:ident) => {
            assert_ne!(
                c0.$field,
                c1.$field,
                "{}: bucket 0 and 1 are identical -- looks like a copy-paste",
                stringify!($field)
            );
            assert_ne!(
                c0.$field,
                c2.$field,
                "{}: bucket 0 and 2 are identical -- looks like a copy-paste",
                stringify!($field)
            );
            assert_ne!(
                c0.$field,
                c3.$field,
                "{}: bucket 0 and 3 are identical -- looks like a copy-paste",
                stringify!($field)
            );
            assert_ne!(
                c1.$field,
                c2.$field,
                "{}: bucket 1 and 2 are identical -- looks like a copy-paste",
                stringify!($field)
            );
            assert_ne!(
                c1.$field,
                c3.$field,
                "{}: bucket 1 and 3 are identical -- looks like a copy-paste",
                stringify!($field)
            );
            assert_ne!(
                c2.$field,
                c3.$field,
                "{}: bucket 2 and 3 are identical -- looks like a copy-paste",
                stringify!($field)
            );
        };
    }

    assert_all_buckets_differ!(txb_skip_cdf);
    assert_all_buckets_differ!(txb_skip_cdf_chroma);
    // `dc_sign` is the one real exception: dav1d's own `default_coef_cdf[0..=3].dc_sign` is
    // *genuinely* byte-for-byte identical across all 4 qindex buckets in the reference source
    // (confirmed directly against `cdf.c` -- every other field's bucket varies, only this
    // one's sign-bit default doesn't) -- so the non-degenerate check here is the opposite of
    // every other field: bucket 0 and 3 must match, proving the port didn't accidentally
    // invent variation dav1d's source doesn't have.
    assert_eq!(
        c0.dc_sign_cdf, c3.dc_sign_cdf,
        "dc_sign_cdf: dav1d's real default is identical across all 4 qindex buckets -- \
         buckets should match exactly, not diverge"
    );
    assert_eq!(
        c0.dc_sign_cdf_chroma, c3.dc_sign_cdf_chroma,
        "dc_sign_cdf_chroma: dav1d's real default is identical across all 4 qindex buckets -- \
         buckets should match exactly, not diverge"
    );
    assert_all_buckets_differ!(eob_bin_16_cdf);
    assert_all_buckets_differ!(eob_bin_16_cdf_chroma);
    assert_all_buckets_differ!(eob_bin_512_cdf);
    assert_all_buckets_differ!(eob_bin_512_cdf_chroma);
    assert_all_buckets_differ!(eob_hi_bit_cdf);
    assert_all_buckets_differ!(eob_hi_bit_cdf_chroma);
    assert_all_buckets_differ!(coeff_base_eob_cdf);
    assert_all_buckets_differ!(coeff_base_eob_cdf_chroma);
    assert_all_buckets_differ!(coeff_base_cdf);
    assert_all_buckets_differ!(coeff_base_cdf_chroma);
    assert_all_buckets_differ!(coeff_br_cdf);
    assert_all_buckets_differ!(coeff_br_cdf_chroma);

    // Every other (qcat-independent) field must stay identical across buckets -- only the
    // residual-coefficient family is qindex-bucketed in real AV1.
    assert_eq!(c0.partition_cdfs, c3.partition_cdfs);
    assert_eq!(c0.skip_cdf, c3.skip_cdf);
    assert_eq!(c0.txsz_cdf, c3.txsz_cdf);
    assert_eq!(c0.txtp_intra1_cdf, c3.txtp_intra1_cdf);
}

/// `qcat.min(3)` should clamp rather than panic for any caller that passes an un-derived
/// value >3 (dav1d's real bucket count) -- matches `new_with_qcat`'s doc.
#[test]
fn new_with_qcat_clamps_values_above_three() {
    let c3 = CdfContext::new_with_qcat(3);
    let c_over = CdfContext::new_with_qcat(200);
    assert_eq!(c3.coeff_base_cdf, c_over.coeff_base_cdf);
    assert_eq!(c3.txb_skip_cdf, c_over.txb_skip_cdf);
}

/// `new()` must stay byte-for-byte equivalent to `new_with_qcat(0)` -- every pre-existing
/// caller (tests, `tile/partition.rs`'s no-real-caller helper) relies on this being a true
/// zero-behavior-change wrapper.
#[test]
fn new_is_equivalent_to_new_with_qcat_zero() {
    let via_new = CdfContext::new();
    let via_explicit = CdfContext::new_with_qcat(0);
    assert_eq!(via_new.txb_skip_cdf, via_explicit.txb_skip_cdf);
    assert_eq!(via_new.coeff_base_cdf, via_explicit.coeff_base_cdf);
    assert_eq!(via_new.coeff_br_cdf, via_explicit.coeff_br_cdf);
    assert_eq!(via_new.dc_sign_cdf, via_explicit.dc_sign_cdf);
    assert_eq!(via_new.partition_cdfs, via_explicit.partition_cdfs);
}

#[test]
fn mv_component_cdfs_match_dav1d_defaults() {
    let mut context = CdfContext::new();
    let comp = context.get_mv_component_cdfs_mut(0);
    assert_eq!(comp.sign[0], 16384);
    assert_eq!(comp.classes.len(), 12);
    assert_eq!(comp.classes[0], 32768 - 28672);
    assert_eq!(comp.class0[0], 32768 - 27648);
    assert_eq!(comp.class0_fp[1][1], 32768 - 21248);
    assert_eq!(comp.class_n[9][0], 32768 - 30720);
    assert_eq!(comp.class_n_fp[2], 32768 - 21248);
    assert_eq!(comp.class0_hp[0], 32768 - 20480);
    assert_eq!(comp.class_n_hp[0], 32768 - 16384);
    // Both components start from identical defaults.
    let other = context.get_mv_component_cdfs_mut(1).classes.clone();
    assert_eq!(context.get_mv_component_cdfs_mut(0).classes, other);
}

#[test]
fn biased_partition_cdfs_have_the_requested_alphabet_and_end_at_the_scale() {
    // 4x4 (one symbol), 8x8 (four) and the 10-symbol alphabet of 16x16 and larger.
    for n in [1usize, 4, 10] {
        let cdf = PartitionCdf::biased_none(n);
        assert_eq!(cdf.num_symbols, n);
        assert_eq!(cdf.cdf.len(), n + 1, "{n} symbols + the leading 0");
        assert_eq!(cdf.cdf[0], 0);
        assert_eq!(
            *cdf.cdf.last().unwrap(),
            CDF_SCALE,
            "{n}: last entry is exactly 32768"
        );
        assert!(
            cdf.cdf.windows(2).all(|w| w[0] <= w[1]),
            "{n}: cumulative values never decrease: {:?}",
            cdf.cdf
        );
    }
    // NONE keeps the largest share in every multi-symbol alphabet.
    for n in [4usize, 10] {
        let cdf = PartitionCdf::biased_none(n);
        let shares: Vec<u16> = cdf.cdf.windows(2).map(|w| w[1] - w[0]).collect();
        assert_eq!(shares.iter().max(), shares.first(), "{n}: {shares:?}");
    }
    // The documented NONE shares: 60% for the 8x8 alphabet, 50% for the 10-symbol one.
    assert_eq!(
        PartitionCdf::biased_none(4).cdf[1],
        (CDF_SCALE as f32 * 0.6) as u16
    );
    assert_eq!(
        PartitionCdf::biased_none(10).cdf[1],
        (CDF_SCALE as f32 * 0.5) as u16
    );
    // The 10-symbol shape ends with the two small 4-way partitions, a few percent each.
    let ten = PartitionCdf::biased_none(10);
    for (name, share) in [
        ("HORZ_4", ten.cdf[9] - ten.cdf[8]),
        ("VERT_4", ten.cdf[10] - ten.cdf[9]),
    ] {
        let percent = f32::from(share) * 100.0 / f32::from(CDF_SCALE);
        assert!(
            (2.0..=5.0).contains(&percent),
            "{name} {percent:.2}% of {:?}",
            ten.cdf
        );
    }
}

#[test]
fn binary_and_multi_symbol_builders_store_32768_minus_each_probability() {
    assert_eq!(binary_ctx_cdf(0), [CDF_SCALE, 0, 0]);
    assert_eq!(binary_ctx_cdf(CDF_SCALE), [0, 0, 0]);
    assert_eq!(binary_ctx_cdf(31671), [1097, 0, 0]);
    assert_eq!(
        multi_ctx_cdf(&[]),
        [0, 0],
        "one symbol: boundary and count only"
    );
    assert_eq!(multi_ctx_cdf(&[1, 2, CDF_SCALE]), [32767, 32766, 0, 0, 0]);
}

#[test]
fn tx_size_class_steps_up_just_above_each_power_of_two() {
    let classes: Vec<usize> = [0, 1, 4, 5, 8, 9, 16, 17, 32, 33, 64, 128, u32::MAX]
        .into_iter()
        .map(tx_size_class)
        .collect();
    assert_eq!(classes, [0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 4, 4]);
}

/// The spec's `split_or_horz` / `split_or_vert` sums (9.3.1, `psum` over the ascending
/// `partitionCdf`, read as the probability of the `1` outcome), written from the spec text: the
/// symbols each binary choice folds into SPLIT, without the 4-way term at 128x128.
fn spec_psum(descending: &[u16], vert: bool) -> u16 {
    // Probability of symbol k from the descending form: d[k-1] - d[k], d[-1] = 32768.
    let n_symbols = descending.len() - 1;
    let p = |k: usize| -> u32 {
        if k >= n_symbols {
            return 0;
        }
        let above = if k == 0 {
            32768
        } else {
            u32::from(descending[k - 1])
        };
        above - u32::from(descending[k])
    };
    const HORZ: usize = 1;
    const VERT: usize = 2;
    const SPLIT: usize = 3;
    const HORZ_A: usize = 4;
    const HORZ_B: usize = 5;
    const VERT_A: usize = 6;
    const VERT_B: usize = 7;
    const HORZ_4: usize = 8;
    const VERT_4: usize = 9;
    let is_128 = n_symbols == 8;
    let sum = if vert {
        p(HORZ) + p(SPLIT) + p(HORZ_A) + p(HORZ_B) + p(VERT_A) + if is_128 { 0 } else { p(HORZ_4) }
    } else {
        p(VERT) + p(SPLIT) + p(HORZ_A) + p(VERT_A) + p(VERT_B) + if is_128 { 0 } else { p(VERT_4) }
    };
    sum as u16
}

/// A descending partition CDF of `n_symbols` symbols from arbitrary cut points, with a count.
fn partition_cdf(n_symbols: usize, cuts: &[u16], count: u16) -> Vec<u16> {
    let mut d: Vec<u16> = cuts[..n_symbols - 1].iter().map(|c| c % 32769).collect();
    d.sort_unstable_by(|a, b| b.cmp(a));
    d.push(0);
    d.push(count);
    d
}

#[test]
fn split_or_horz_and_vert_match_the_spec_sums_on_every_default() {
    for qcat in 0..4 {
        let mut c = CdfContext::new_with_qcat(qcat);
        for log2 in 4..=7 {
            for ctx in 0..4 {
                let cdf = c.get_partition_cdf_mut(log2, ctx).to_vec();
                assert_eq!(
                    split_or_horz_prob(&cdf),
                    spec_psum(&cdf, false),
                    "{log2} {ctx}"
                );
                assert_eq!(
                    split_or_vert_prob(&cdf),
                    spec_psum(&cdf, true),
                    "{log2} {ctx}"
                );
            }
        }
    }
}

/// The adaptation counter past the last boundary is not a probability: however large, it does
/// not reach the sums (the 8x8 alphabet has no symbol at that index).
#[test]
fn split_probabilities_ignore_the_adaptation_counter() {
    for count in [0, 1, 32, u16::MAX] {
        let eight = [13636, 7258, 2376, 0, count];
        assert_eq!(split_or_horz_prob(&eight), 7258);
        assert_eq!(split_or_vert_prob(&eight), 13636 - 7258 + 2376);
        let mut x128 = vec![4869, 4549, 4239, 284, 229, 149, 129, 0, count];
        assert_eq!(split_or_horz_prob(&x128), 4549 - 229 + 149);
        assert_eq!(split_or_vert_prob(&x128), 4869 - 4549 + 4239 - 129);
        x128.clear();
        assert_eq!(split_or_horz_prob(&x128), 0, "an empty slice has no mass");
        assert_eq!(split_or_vert_prob(&x128), 0);
    }
}

/// A CDF that is not descending (never produced by the defaults or by adaptation) still gives a
/// probability inside `0..=32768`.
#[test]
fn split_probabilities_are_clamped_to_the_cdf_scale() {
    // horz: d1 - d4 + d5 + d8 - d7; vert: d0 - d1 + d2 - d6 + d7 - d8. Each sum lands on
    // -32768 or 65536, which a plain cast would wrap to 32768 or 0.
    let horz_below = [0, 0, 0, 0, 32768, 0, 0, 0, 0, 0, 0];
    assert_eq!(split_or_horz_prob(&horz_below), 0);
    let vert_below = [0, 32768, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    assert_eq!(split_or_vert_prob(&vert_below), 0);
    let horz_above = [0, 32768, 0, 0, 0, 32768, 0, 0, 0, 0, 0];
    assert_eq!(split_or_horz_prob(&horz_above), CDF_SCALE);
    let vert_above = [32768, 0, 32768, 0, 0, 0, 0, 0, 0, 0, 0];
    assert_eq!(split_or_vert_prob(&vert_above), CDF_SCALE);
}

proptest::proptest! {
    /// Differential: any descending CDF of the 16x16..64x64 (10 symbols), 128x128 (8) or 8x8
    /// (4) shape, with any counter, against the spec's sums.
    #[test]
    fn split_probabilities_match_the_spec_for_any_cdf(
        cuts in proptest::collection::vec(proptest::prelude::any::<u16>(), 9),
        n_symbols in proptest::sample::select(vec![4usize, 8, 10]),
        count in proptest::prelude::any::<u16>(),
    ) {
        let cdf = partition_cdf(n_symbols, &cuts, count);
        proptest::prop_assert_eq!(split_or_horz_prob(&cdf), spec_psum(&cdf, false), "{:?}", &cdf);
        proptest::prop_assert_eq!(split_or_vert_prob(&cdf), spec_psum(&cdf, true), "{:?}", &cdf);
    }

    /// `uniform(n)` is a cumulative table from 0 to exactly 32768 with steps that differ by at
    /// most one.
    #[test]
    fn uniform_partition_cdfs_split_the_scale_evenly(n in 1usize..=32768) {
        let cdf = PartitionCdf::uniform(n);
        proptest::prop_assert_eq!(cdf.num_symbols, n);
        proptest::prop_assert_eq!(cdf.cdf.len(), n + 1);
        proptest::prop_assert_eq!(cdf.cdf[0], 0);
        proptest::prop_assert_eq!(cdf.cdf[n], CDF_SCALE);
        let steps: Vec<u16> = cdf.cdf.windows(2).map(|w| w[1] - w[0]).collect();
        let (lo, hi) = (*steps.iter().min().unwrap(), *steps.iter().max().unwrap());
        proptest::prop_assert!(hi - lo <= 1, "{n}: steps {lo}..{hi}");
    }
}
