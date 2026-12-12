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

    /// Histogram counts add up to the number of values (for values small enough that the
    /// `max + 0.001` end of the last bin is representable), and stats agree with a sort.
    #[test]
    fn prop_histogram_and_stats(
        values in proptest::collection::vec(-1000.0f32..1000.0, 1..60),
        bins in 1usize..12,
    ) {
        let h = MetricsHistogram::new(MetricType::Custom, values.clone(), bins);
        prop_assert_eq!(h.bins.len(), bins);
        prop_assert_eq!(h.bins.iter().map(|b| b.count).sum::<usize>(), values.len());
        let freq: f32 = h.bins.iter().map(|b| b.frequency).sum();
        prop_assert!((freq - 1.0).abs() < 1e-4);
        let s = SummaryStats::calculate(values.clone()).unwrap();
        let mut sorted = values.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        prop_assert_eq!(s.min, sorted[0]);
        prop_assert_eq!(s.max, sorted[sorted.len() - 1]);
        prop_assert!(s.min <= s.p5 && s.p5 <= s.median && s.median <= s.p95 && s.p95 <= s.max);
        // Worst frames are the smallest values, in ascending order.
        let w = WorstFrames::new(MetricType::Custom, &series(MetricType::Custom, &values), 3);
        prop_assert_eq!(&w.values[..], &sorted[..w.values.len()]);
    }
}
