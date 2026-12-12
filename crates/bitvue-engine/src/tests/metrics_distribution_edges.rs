//! Metrics distribution panel: cache paths, empty selections, histogram edges (#573).

use crate::metrics_distribution::*;
use proptest::prelude::*;

fn series(t: MetricType, values: &[f32]) -> MetricSeries {
    let mut s = MetricSeries::new(t);
    for (i, &v) in values.iter().enumerate() {
        s.add_point(MetricPoint::new(i, v));
    }
    s
}

fn panel(values: &[f32]) -> MetricsDistributionPanel {
    let mut p = MetricsDistributionPanel::new(4);
    p.add_series(series(MetricType::PsnrY, values));
    p
}

#[test]
fn no_series_for_the_current_metric_gives_nothing() {
    let mut p = panel(&[30.0, 40.0]);
    p.set_metric(MetricType::Vmaf);
    assert!(p.get_histogram().is_none());
    assert!(p.get_stats().is_none());
    assert!(p.get_worst_frames(3).is_none());
    p.set_selection(vec![0]);
    assert!(p.get_selection_histogram().is_none());
    assert!(p.get_selection_stats().is_none());
}

#[test]
fn empty_selection_and_selection_outside_the_series() {
    let mut p = panel(&[30.0, 40.0, 35.0]);
    assert!(p.get_selection_histogram().is_none());
    assert!(p.get_selection_stats().is_none());
    // Indices the series does not have: nothing to compute.
    p.set_selection(vec![7, 8]);
    assert!(p.get_selection_histogram().is_none());
    assert!(p.get_selection_stats().is_none());
    p.set_selection(vec![0, 2]);
    let h = p.get_selection_histogram().unwrap();
    assert_eq!(h.bins.iter().map(|b| b.count).sum::<usize>(), 2);
    let s = *p.get_selection_stats().unwrap();
    assert_eq!((s.count, s.min, s.max), (2, 30.0, 35.0));
}

#[test]
fn cached_results_survive_no_op_changes_and_clear_on_real_ones() {
    let mut p = panel(&[30.0, 40.0, 35.0]);
    p.set_selection(vec![1]);
    p.get_histogram().unwrap();
    p.get_stats().unwrap();
    p.get_selection_stats().unwrap();
    p.get_worst_frames(1).unwrap();
    // Same metric, same selection: caches kept.
    p.set_metric(MetricType::PsnrY);
    p.set_selection(vec![1]);
    assert!(p.cached_histogram.is_some());
    assert!(p.cached_stats.is_some());
    assert!(p.cached_selection_stats.is_some());
    assert!(p.cached_worst_frames.is_some());
    // A cached value is returned as is, even if the series changed underneath without
    // going through add_series.
    p.series.get_mut(&MetricType::PsnrY).unwrap().data.clear();
    assert_eq!(p.get_stats().unwrap().count, 3);
    assert_eq!(p.get_worst_frames(1).unwrap().frame_indices, vec![0]);
    assert_eq!(p.get_selection_stats().unwrap().max, 40.0);
    assert_eq!(
        p.get_histogram()
            .unwrap()
            .bins
            .iter()
            .map(|b| b.count)
            .sum::<usize>(),
        3
    );
    // Clearing an empty selection is a no-op; clearing a real one drops the caches.
    p.clear_selection();
    assert!(p.cached_stats.is_none());
    p.get_stats();
    p.clear_selection();
    assert!(p.cached_stats.is_none()); // series is empty now, nothing re-cached
}

#[test]
fn clear_selection_when_nothing_is_selected_keeps_caches() {
    let mut p = panel(&[1.0, 2.0]);
    p.get_stats().unwrap();
    p.clear_selection();
    assert!(p.cached_stats.is_some());
    p.set_metric(MetricType::SsimY);
    assert!(p.cached_stats.is_none());
}

#[test]
fn histogram_get_bin_edges() {
    let h = MetricsHistogram::new(MetricType::PsnrY, vec![10.0, 20.0, 30.0], 2);
    assert_eq!(h.range, (10.0, 30.0));
    assert_eq!(h.get_bin(10.0).unwrap().start, 10.0);
    // The last bin includes the max.
    assert_eq!(h.get_bin(30.0).unwrap().count, 2);
    assert!(h.get_bin(9.99).is_none());
    assert!(h.get_bin(31.0).is_none());
    assert!(h.get_bin(f32::NAN).is_none());
    assert!((h.max_frequency() - 2.0 / 3.0).abs() < 1e-6);
    let empty = MetricsHistogram::new(MetricType::PsnrY, vec![], 5);
    assert!(empty.bins.is_empty());
    assert_eq!(empty.max_frequency(), 0.0);
    assert!(empty.get_bin(0.0).is_none());
    // All values equal: everything lands in the last bin.
    let flat = MetricsHistogram::new(MetricType::SsimY, vec![0.5; 4], 3);
    assert_eq!(
        flat.bins.iter().map(|b| b.count).collect::<Vec<_>>(),
        vec![0, 0, 4]
    );
}

#[test]
fn histogram_keeps_a_max_too_large_for_the_old_epsilon() {
    // #876: in f32, 40000 + 0.001 == 40000, so the last bin [30000, 40000) dropped the max.
    let h = MetricsHistogram::new(MetricType::Custom, vec![0.0, 40000.0], 4);
    assert_eq!(
        h.bins.iter().map(|b| b.count).collect::<Vec<_>>(),
        vec![1, 0, 0, 1]
    );
    assert_eq!(h.bins[3].end, 40000.0);
    assert_eq!(h.get_bin(40000.0).unwrap().start, 30000.0);
    assert!(h.get_bin(40000.004).is_none());
    // Half-open inner bins: a value on an inner edge belongs to the upper bin.
    assert_eq!(h.get_bin(10000.0).unwrap().start, 10000.0);
}

#[test]
fn stats_and_worst_frames_skip_nan() {
    // #876: partial_cmp().unwrap() panicked on NaN. A NaN is not a measurement, so it is left
    // out, like the histogram leaves it out of every bin.
    let s = SummaryStats::calculate(vec![f32::NAN, 3.0, 1.0, -f32::NAN]).unwrap();
    assert_eq!((s.count, s.min, s.max, s.mean), (2, 1.0, 3.0, 2.0));
    assert!(SummaryStats::calculate(vec![f32::NAN]).is_none());
    let w = WorstFrames::new(
        MetricType::PsnrY,
        &series(MetricType::PsnrY, &[30.0, f32::NAN, 20.0, 25.0]),
        3,
    );
    assert_eq!(w.frame_indices, vec![2, 3, 0]);
    assert_eq!(w.values, vec![20.0, 25.0, 30.0]);
    assert!(!w.contains(1));
    // Through the panel as well.
    let mut p = panel(&[f32::NAN, 40.0]);
    assert_eq!(p.get_stats().unwrap().count, 1);
    assert_eq!(p.get_worst_frames(5).unwrap().frame_indices, vec![1]);
}

#[test]
fn selection_histogram_is_served_from_the_cache() {
    // #879: the selection histogram was compared against the full-dataset key, so it was
    // rebuilt on every call. Changing the series data behind the panel's back (no
    // invalidation) shows whether a call recomputed or hit the cache.
    let mut p = panel(&[10.0, 20.0, 30.0, 40.0]);
    p.set_selection(vec![0, 1]);
    let first = p.get_selection_histogram().unwrap().bins.clone();
    assert_eq!(first.iter().map(|b| b.count).sum::<usize>(), 2);
    p.series.get_mut(&MetricType::PsnrY).unwrap().data[1].value = 11.0;
    assert_eq!(
        p.get_selection_histogram().unwrap().bins,
        first,
        "cache hit"
    );
    // The full-dataset histogram does not evict the selection one (and vice versa).
    p.get_histogram();
    assert_eq!(
        p.get_selection_histogram().unwrap().bins,
        first,
        "still a hit"
    );
    // A real change recomputes, now with the edited value.
    p.set_selection(vec![0, 1, 2]);
    let after = p.get_selection_histogram().unwrap();
    assert_eq!(after.range, (10.0, 30.0));
    assert_eq!(after.bins.iter().map(|b| b.count).sum::<usize>(), 3);
    // Changing bin_count directly (no invalidation) is caught by the key.
    p.bin_count = 2;
    assert_eq!(p.get_selection_histogram().unwrap().bins.len(), 2);
    // Same for a directly edited selection.
    p.selected_frames = vec![3];
    assert_eq!(p.get_selection_histogram().unwrap().range, (40.0, 40.0));
    // A selection with no frames in the series gives nothing, not the previous histogram.
    p.selected_frames = vec![99];
    assert!(p.get_selection_histogram().is_none());
}

#[test]
fn histogram_puts_infinities_in_the_edge_bins() {
    // #883: an infinite value made the bin width infinite and every edge NaN, so no value was
    // counted. The range is taken over the finite values; an infinity is still a measurement
    // (PSNR of identical frames), so -inf goes to the first bin and +inf to the last. NaN is
    // not a measurement and stays out of every bin (#876).
    let h = MetricsHistogram::new(
        MetricType::PsnrY,
        vec![f32::NEG_INFINITY, 0.0, 10.0, f32::INFINITY, f32::NAN],
        2,
    );
    assert_eq!(h.range, (0.0, 10.0));
    assert_eq!(
        h.bins.iter().map(|b| b.count).collect::<Vec<_>>(),
        vec![2, 2]
    );
    assert_eq!((h.bins[0].start, h.bins[1].end), (0.0, 10.0));
    assert_eq!(h.get_bin(f32::NEG_INFINITY).unwrap().start, 0.0);
    assert_eq!(h.get_bin(f32::INFINITY).unwrap().start, 5.0);
    assert!(h.get_bin(f32::NAN).is_none());
    // Finite values outside the range still have no bin.
    assert!(h.get_bin(10.5).is_none());
    // Only infinities: the finite range is empty, so it is (0, 0) like an empty input.
    let inf = MetricsHistogram::new(MetricType::PsnrY, vec![f32::INFINITY; 3], 3);
    assert_eq!(inf.range, (0.0, 0.0));
    assert_eq!(
        inf.bins.iter().map(|b| b.count).collect::<Vec<_>>(),
        vec![0, 0, 3]
    );
}

#[test]
fn worst_frames_cache_follows_max_count() {
    // #883: the cached list ignored max_count.
    let mut p = panel(&[50.0, 10.0, 40.0, 20.0, 30.0]);
    assert_eq!(p.get_worst_frames(1).unwrap().frame_indices, vec![1]);
    assert_eq!(p.get_worst_frames(3).unwrap().frame_indices, vec![1, 3, 4]);
    assert_eq!(p.get_worst_frames(3).unwrap().max_count, 3);
    assert_eq!(
        p.get_worst_frames(0).unwrap().frame_indices,
        Vec::<usize>::new()
    );
}

#[test]
fn reference_context_progress_and_series() {
    let mut ctx = ReferenceComparisonContext::new("a".into(), "b".into(), 2, 2, 8, "420".into(), 0);
    assert_eq!(ctx.progress(), 0.0);
    assert!(ctx.is_complete());
    ctx.total_frames = 4;
    let mut r0 = FrameMetricResult::new(0);
    r0.psnr_y = Some(40.0);
    let mut r1 = FrameMetricResult::new(1);
    r1.ssim_y = Some(0.9);
    ctx.add_frame_result(r0);
    ctx.add_frame_result(r1);
    assert_eq!(ctx.progress(), 0.5);
    assert!(!ctx.is_complete());
    // Frames without a value for the metric are left out of the series.
    let psnr = ctx.to_series(MetricType::PsnrY);
    assert_eq!(psnr.data, vec![MetricPoint::new(0, 40.0)]);
    assert_eq!(
        ctx.to_series(MetricType::SsimY).data,
        vec![MetricPoint::new(1, 0.9)]
    );
    assert!(ctx.to_series(MetricType::Custom).data.is_empty());
}

#[test]
fn calculator_rejects_empty_and_mismatched_planes() {
    let c = MetricCalculator::default();
    assert_eq!(c.calculate_mse(&[1, 2], &[1]), 0.0);
    assert_eq!(c.calculate_mse(&[], &[]), 0.0);
    assert!(c.calculate_psnr_y(&[], &[]).is_none());
    assert!(c.calculate_psnr_y(&[1], &[1, 2]).is_none());
    assert!(c.calculate_ssim_y(&[1, 2], &[1]).is_none());
    let r = c.calculate_frame(5, &[1, 2], &[1]);
    assert_eq!(
        (r.display_idx, r.psnr_y, r.ssim_y, r.vmaf),
        (5, None, None, None)
    );
    assert_eq!(c.calculate_psnr_y(&[9, 9], &[9, 9]), Some(100.0));
}

/// #884: the bit depth sets the PSNR peak; outside 1..=16 there is no calculator.
#[test]
fn calculator_bit_depth_contract() {
    for bd in [0u8, 17, 32, u8::MAX] {
        assert!(MetricCalculator::try_new(bd).is_none(), "{bd}");
    }
    for (bd, peak) in [(1u8, 1.0f32), (8, 255.0), (12, 4095.0), (16, 65535.0)] {
        let c = MetricCalculator::try_new(bd).unwrap();
        assert_eq!(c.bit_depth, bd);
        let p = c.calculate_psnr_y(&[0, 0], &[1, 1]).unwrap();
        assert!((p - 20.0 * peak.log10()).abs() < 1e-3, "{bd}: {p}");
    }
    assert_eq!(MetricCalculator::default().bit_depth, 8);
}

#[test]
#[should_panic(expected = "bit_depth must be 1..=16")]
fn calculator_new_panics_outside_the_bit_depth_range() {
    MetricCalculator::new(0);
}

#[test]
fn lane_normalization_and_comparison_tolerance() {
    let lane = MetricSeriesLane::from_series(&series(MetricType::SsimY, &[]), 0.5);
    assert_eq!(lane.range, (0.0, 1.0));
    let mut flat = lane.clone();
    flat.range = (3.0, 3.0);
    assert_eq!(flat.normalized_y(3.0), 0.5);
    assert_eq!(lane.normalized_y(2.0), 1.0);
    assert_eq!(lane.normalized_y(-1.0), 0.0);

    let a = series(MetricType::PsnrY, &[30.0, 30.0, 30.0]);
    let mut b = series(MetricType::PsnrY, &[30.05, 31.0, 29.0]);
    b.add_point(MetricPoint::new(9, 50.0)); // no partner in A
    let mut a2 = a.clone();
    a2.add_point(MetricPoint::new(8, 10.0)); // no partner in B
    let s = MetricComparisonSummary::compare(MetricType::PsnrY, &a2, &b, 0.1);
    assert_eq!(
        (
            s.frames_equal,
            s.frames_b_better,
            s.frames_a_better,
            s.total_frames
        ),
        (1, 1, 1, 3)
    );
    // A difference exactly at the tolerance is not "equal".
    let s = MetricComparisonSummary::compare(
        MetricType::PsnrY,
        &series(MetricType::PsnrY, &[1.0]),
        &series(MetricType::PsnrY, &[1.5]),
        0.5,
    );
    assert_eq!((s.frames_equal, s.frames_b_better), (0, 1));
    let empty = MetricComparisonSummary::compare(
        MetricType::PsnrY,
        &series(MetricType::PsnrY, &[]),
        &series(MetricType::PsnrY, &[]),
        0.1,
    );
    assert_eq!(
        (empty.avg_a, empty.avg_b, empty.total_frames),
        (0.0, 0.0, 0)
    );
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 128, failure_persistence: None, ..ProptestConfig::default() })]

    /// Histogram counts add up to the number of values at any magnitude, each value is in the
    /// bin `get_bin` names, and stats agree with a sort.
    #[test]
    fn prop_histogram_and_stats(
        values in prop_oneof![
            proptest::collection::vec(-1000.0f32..1000.0, 1..60),
            proptest::collection::vec(-1e9f32..1e9, 1..60),
            proptest::collection::vec(
                prop_oneof![8 => -1000.0f32..1000.0, 1 => Just(f32::INFINITY), 1 => Just(f32::NEG_INFINITY)],
                1..60,
            ),
        ],
        bins in 1usize..12,
    ) {
        let h = MetricsHistogram::new(MetricType::Custom, values.clone(), bins);
        prop_assert_eq!(h.bins.len(), bins);
        prop_assert_eq!(h.bins.iter().map(|b| b.count).sum::<usize>(), values.len());
        let freq: f32 = h.bins.iter().map(|b| b.frequency).sum();
        prop_assert!((freq - 1.0).abs() < 1e-4);
        for &v in &values {
            let bin = h.get_bin(v);
            prop_assert!(bin.is_some(), "{} not in any bin", v);
            prop_assert!(bin.unwrap().count > 0);
        }
        let s = SummaryStats::calculate(values.clone()).unwrap();
        let mut sorted = values.clone();
        sorted.sort_by(f32::total_cmp);
        prop_assert_eq!(s.min, sorted[0]);
        prop_assert_eq!(s.max, sorted[sorted.len() - 1]);
        prop_assert!(s.min <= s.p5 && s.p5 <= s.median && s.median <= s.p95 && s.p95 <= s.max);
        // Worst frames are the smallest values, in ascending order.
        let w = WorstFrames::new(MetricType::Custom, &series(MetricType::Custom, &values), 3);
        prop_assert_eq!(&w.values[..], &sorted[..w.values.len()]);
    }

    /// Metamorphic: inserting NaNs anywhere changes neither the stats nor the worst frames.
    #[test]
    fn prop_nan_samples_are_ignored(
        values in proptest::collection::vec(-1000.0f32..1000.0, 0..30),
        nans in proptest::collection::vec((any::<usize>(), any::<bool>()), 1..5),
    ) {
        let mut with = values.clone();
        for &(at, neg) in &nans {
            with.insert(at % (with.len() + 1), if neg { -f32::NAN } else { f32::NAN });
        }
        prop_assert_eq!(SummaryStats::calculate(with.clone()), SummaryStats::calculate(values.clone()));
        let w = WorstFrames::new(MetricType::Custom, &series(MetricType::Custom, &with), 4);
        let plain = WorstFrames::new(MetricType::Custom, &series(MetricType::Custom, &values), 4);
        prop_assert_eq!(&w.values, &plain.values);
        prop_assert!(w.values.iter().all(|v| !v.is_nan()));
    }

    /// Model check: through any sequence of panel operations, the cached selection and full
    /// histograms equal a fresh computation from the current state.
    #[test]
    fn prop_cached_histograms_match_a_fresh_computation(
        values in proptest::collection::vec(0.0f32..100.0, 0..12),
        ops in proptest::collection::vec((0u8..5, proptest::collection::vec(0usize..14, 0..5)), 0..20),
    ) {
        let mut p = panel(&values);
        p.add_series(series(MetricType::SsimY, &values.iter().map(|v| v / 100.0).collect::<Vec<_>>()));
        for (op, sel) in ops {
            match op {
                0 => p.set_selection(sel),
                1 => p.clear_selection(),
                2 => p.set_metric(if sel.len() % 2 == 0 { MetricType::PsnrY } else { MetricType::SsimY }),
                3 => p.bin_count = 1 + sel.len(),
                _ => {}
            }
            let metric = p.current_metric;
            let data = p.series[&metric].clone();
            let want_sel = if p.selected_frames.is_empty() {
                None
            } else {
                let v = data.values_for_selection(&p.selected_frames);
                (!v.is_empty()).then(|| MetricsHistogram::new(metric, v, p.bin_count))
            };
            let got_sel = p.get_selection_histogram().cloned();
            prop_assert_eq!(got_sel.as_ref().map(|h| (&h.bins, h.range)), want_sel.as_ref().map(|h| (&h.bins, h.range)));
            let want = MetricsHistogram::new(metric, data.values(), p.bin_count);
            let got = p.get_histogram().unwrap();
            prop_assert_eq!((&got.bins, got.range), (&want.bins, want.range));
        }
    }
}
