//! Block metrics: grid bounds, empty input, length mismatch, threshold direction (#573).

use crate::block_metrics::*;
use proptest::prelude::*;

fn grid_with(metric: BlockMetricType, values: &[f32]) -> BlockMetricsGrid {
    let mut g = BlockMetricsGrid::new(0, values.len() as u32 * 8, 8, 8, metric);
    g.values = values.to_vec();
    g
}

#[test]
fn normalized_clamps_to_the_typical_range() {
    for (t, lo, hi) in [
        (BlockMetricType::Psnr, 20.0, 50.0),
        (BlockMetricType::Ssim, 0.0, 1.0),
        (BlockMetricType::Mse, 0.0, 1000.0),
        (BlockMetricType::Mad, 0.0, 100.0),
    ] {
        assert_eq!(t.typical_range(), (lo, hi));
        let v = |x| BlockMetricValue::new(0, 0, x, t).normalized();
        assert_eq!(v(lo - 1.0), 0.0, "{t:?}");
        assert_eq!(v(lo), 0.0, "{t:?}");
        assert_eq!(v((lo + hi) / 2.0), 0.5, "{t:?}");
        assert_eq!(v(hi), 1.0, "{t:?}");
        assert_eq!(v(hi + 1.0), 1.0, "{t:?}");
        let g = grid_with(t, &[hi * 2.0]);
        assert_eq!(g.get_normalized(0, 0), Some(1.0));
        assert_eq!(g.get_normalized(1, 0), None);
    }
    assert_eq!(BlockMetricType::Mse.name(), "MSE");
    assert_eq!(BlockMetricType::Mad.unit(), "");
    assert!(!BlockMetricType::Mad.higher_is_better());
}

#[test]
fn grid_get_and_set_outside_the_grid() {
    // 17x9 with 8x8 blocks: 3x2 blocks, the last column and row are partial.
    let mut g = BlockMetricsGrid::new(3, 17, 9, 8, BlockMetricType::Psnr);
    assert_eq!(
        (g.width_blocks, g.height_blocks, g.total_blocks()),
        (3, 2, 6)
    );
    g.set(2, 1, 9.0);
    assert_eq!(g.get(2, 1), Some(9.0));
    for (x, y) in [(3, 0), (0, 2), (3, 2), (u32::MAX, 0)] {
        g.set(x, y, 1.0);
        assert_eq!(g.get(x, y), None, "({x},{y})");
    }
    assert_eq!(g.values.iter().filter(|&&v| v != 0.0).count(), 1);
    assert_eq!(g.block_to_pixel_range(2, 1), (16, 8, 17, 9));
    assert_eq!(g.pixel_to_block(16, 8), (2, 1));
}

#[test]
fn grid_with_a_short_values_vector_does_not_panic() {
    // `values` is public; a shorter vector than the block count must not make set/get panic.
    let mut g = BlockMetricsGrid::new(0, 16, 16, 8, BlockMetricType::Mse);
    g.values.truncate(2);
    g.set(1, 1, 5.0);
    assert_eq!(g.get(1, 1), None);
    g.set(1, 0, 5.0);
    assert_eq!(g.get(1, 0), Some(5.0));
    // Blocks without a value get no colour; the others are painted.
    let overlay = BlockMetricsOverlay::new(g, BlockMetricsColorMapper::for_mse());
    let rgba = overlay.to_rgba();
    assert_eq!(rgba.len(), 16 * 16 * 4);
    let px = |x: usize, y: usize| &rgba[(y * 16 + x) * 4..(y * 16 + x) * 4 + 4];
    assert_ne!(px(9, 0), [0, 0, 0, 0]);
    assert_eq!(px(9, 9), [0, 0, 0, 0]);
}

#[test]
fn statistics_of_an_empty_grid() {
    let g = BlockMetricsGrid::new(0, 0, 0, 16, BlockMetricType::Psnr);
    let s = BlockMetricsStatistics::from_grid(&g, 30.0);
    assert_eq!(s.total_blocks, 0);
    assert_eq!((s.min, s.max, s.avg, s.std_dev), (0.0, 0.0, 0.0, 0.0));
    assert_eq!(s.threshold, 30.0);
    assert_eq!(s.quality_percent(), 0.0);
}

#[test]
fn threshold_direction_and_strictness() {
    // Higher is better: strictly below the threshold counts.
    let s = BlockMetricsStatistics::from_grid(
        &grid_with(BlockMetricType::Psnr, &[29.0, 30.0, 31.0]),
        30.0,
    );
    assert_eq!(s.blocks_below_threshold, 1);
    assert!((s.quality_percent() - 200.0 / 3.0).abs() < 1e-4);
    // Lower is better: strictly above the threshold counts.
    for t in [BlockMetricType::Mse, BlockMetricType::Mad] {
        let s = BlockMetricsStatistics::from_grid(&grid_with(t, &[99.0, 100.0, 101.0]), 100.0);
        assert_eq!(s.blocks_below_threshold, 1, "{t:?}");
        assert_eq!((s.min, s.max, s.avg), (99.0, 101.0, 100.0));
        assert!((s.std_dev - (2.0f32 / 3.0).sqrt()).abs() < 1e-5);
    }
    let mse = BlockMetricsColorMapper::for_mse();
    assert!(!mse.is_below_threshold(100.0));
    assert!(mse.is_below_threshold(100.5));
    let ssim = BlockMetricsColorMapper::for_ssim();
    assert!(ssim.is_below_threshold(0.89));
    assert!(!ssim.is_below_threshold(0.9));
}

#[test]
fn format_display() {
    let s =
        BlockMetricsStatistics::from_grid(&grid_with(BlockMetricType::Psnr, &[30.0, 40.0]), 35.0);
    assert_eq!(
        s.format_display(),
        "PSNR: min=30.00dB max=40.00dB avg=35.00dB σ=5.00"
    );
}

#[test]
fn calculator_rejects_empty_and_mismatched_blocks() {
    let c = BlockMetricsCalculator::default();
    for t in [
        BlockMetricType::Psnr,
        BlockMetricType::Ssim,
        BlockMetricType::Mse,
        BlockMetricType::Mad,
    ] {
        assert_eq!(c.calculate_block(&[], &[], t), 0.0, "{t:?}");
        assert_eq!(c.calculate_block(&[1, 2], &[1], t), 0.0, "{t:?}");
        assert_eq!(c.calculate_block(&[1], &[1, 2], t), 0.0, "{t:?}");
    }
}

#[test]
fn calculator_known_values_and_dispatch() {
    let c = BlockMetricsCalculator::new(8, 8);
    let src = [10u8, 20, 30, 40];
    let dst = [12u8, 20, 27, 40];
    assert_eq!(c.calculate_block(&src, &dst, BlockMetricType::Mad), 1.25);
    assert_eq!(c.calculate_block(&src, &dst, BlockMetricType::Mse), 3.25);
    let psnr = c.calculate_block(&src, &dst, BlockMetricType::Psnr);
    assert!((psnr - 10.0 * (255.0f32 * 255.0 / 3.25).log10()).abs() < 1e-4);
    assert_eq!(c.calculate_block(&src, &src, BlockMetricType::Psnr), 100.0);
    assert!((c.calculate_block(&src, &src, BlockMetricType::Ssim) - 1.0).abs() < 1e-6);
    // 10-bit: peak 1023.
    let c10 = BlockMetricsCalculator::new(8, 10);
    let p10 = c10.calculate_psnr_block(&src, &dst);
    assert!((p10 - 10.0 * (1023.0f32 * 1023.0 / 3.25).log10()).abs() < 1e-3);
}

#[test]
fn ssim_of_a_single_pixel_is_defined() {
    // #876: the sample variance divided by n - 1 = 0 and gave NaN. One sample has no spread, so
    // only the luminance term is left.
    let c = BlockMetricsCalculator::default();
    assert_eq!(c.calculate_ssim_block(&[10], &[10]), 1.0);
    let lum = |a: f64, b: f64| {
        let c1 = (0.01f64 * 255.0).powi(2);
        ((2.0 * a * b + c1) / (a * a + b * b + c1)) as f32
    };
    assert_eq!(c.calculate_ssim_block(&[10], &[20]), lum(10.0, 20.0));
    let m = crate::metrics_distribution::MetricCalculator::default();
    assert_eq!(m.calculate_ssim_y(&[10], &[10]), Some(1.0));
    // Two samples still use the n - 1 sample variance.
    let two = c.calculate_ssim_block(&[10, 20], &[10, 20]);
    assert!((two - 1.0).abs() < 1e-6);
}

#[test]
fn color_mappers() {
    let mse = BlockMetricsColorMapper::for_mse();
    assert_eq!(mse.metric_type, BlockMetricType::Mse);
    // Low MSE is green, high is red; alpha is 200 * 0.5.
    assert_eq!(mse.map_color(0.0), [0, 255, 0, 100]);
    assert_eq!(mse.map_color(5000.0), [255, 0, 0, 100]);
    let ssim = BlockMetricsColorMapper::for_ssim();
    assert_eq!(ssim.threshold, 0.9);
    assert_eq!(ssim.map_color(1.0), [0, 255, 0, 100]);
    assert_eq!(
        BlockMetricsColorMapper::default().metric_type,
        BlockMetricType::Psnr
    );
}

#[test]
fn aggregate_over_frames() {
    let mut m = MultiFrameBlockMetrics::new(BlockMetricType::Mse, 8);
    assert!(m.aggregate_statistics(10.0).is_none());
    // Frames that have no blocks give no statistics either.
    m.add_frame(BlockMetricsGrid::new(0, 0, 0, 8, BlockMetricType::Mse));
    assert!(m.aggregate_statistics(10.0).is_none());
    let mut a = grid_with(BlockMetricType::Mse, &[5.0, 15.0]);
    a.display_idx = 1;
    let mut b = grid_with(BlockMetricType::Mse, &[10.0, 20.0]);
    b.display_idx = 2;
    m.add_frame(a);
    m.add_frame(b);
    assert_eq!(m.frame_count(), 3);
    assert!(m.get_frame(2).is_some() && m.get_frame(9).is_none());
    let s = m.aggregate_statistics(10.0).unwrap();
    assert_eq!(s.total_blocks, 4);
    assert_eq!((s.min, s.max, s.avg), (5.0, 20.0, 12.5));
    // Lower is better: 15 and 20 are above 10.
    assert_eq!(s.blocks_below_threshold, 2);

    let mut p = MultiFrameBlockMetrics::new(BlockMetricType::Psnr, 8);
    p.add_frame(grid_with(BlockMetricType::Psnr, &[25.0, 35.0, 30.0]));
    assert_eq!(
        p.aggregate_statistics(30.0).unwrap().blocks_below_threshold,
        1
    );
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 128, failure_persistence: None, ..ProptestConfig::default() })]

    /// Differential: aggregating one frame equals the single-grid statistics, and the
    /// aggregate over several frames does not depend on how values are split across frames.
    #[test]
    fn prop_aggregate_matches_from_grid(
        values in proptest::collection::vec(0.0f32..100.0, 1..40),
        split in 0usize..40,
        threshold in 0.0f32..100.0,
    ) {
        let one = grid_with(BlockMetricType::Mad, &values);
        let single = BlockMetricsStatistics::from_grid(&one, threshold);
        let mut m = MultiFrameBlockMetrics::new(BlockMetricType::Mad, 8);
        m.add_frame(one.clone());
        prop_assert_eq!(m.aggregate_statistics(threshold).unwrap(), single.clone());

        let k = split.min(values.len());
        let mut parts = MultiFrameBlockMetrics::new(BlockMetricType::Mad, 8);
        let mut a = grid_with(BlockMetricType::Mad, &values[..k]);
        a.display_idx = 0;
        let mut b = grid_with(BlockMetricType::Mad, &values[k..]);
        b.display_idx = 1;
        parts.add_frame(a);
        parts.add_frame(b);
        let agg = parts.aggregate_statistics(threshold).unwrap();
        prop_assert_eq!(agg.total_blocks, single.total_blocks);
        prop_assert_eq!(agg.blocks_below_threshold, single.blocks_below_threshold);
        prop_assert_eq!((agg.min, agg.max), (single.min, single.max));
        prop_assert!((agg.avg - single.avg).abs() < 1e-3);
        prop_assert!(single.min <= single.avg + 1e-3 && single.avg <= single.max + 1e-3);
    }

    /// SSIM over any non-empty block is finite, symmetric, at most 1, and 1 for a block with
    /// itself.
    #[test]
    fn prop_block_ssim_is_finite_and_symmetric(
        (a, b) in (1usize..40).prop_flat_map(|n| (
            proptest::collection::vec(any::<u8>(), n),
            proptest::collection::vec(any::<u8>(), n),
        )),
    ) {
        let c = BlockMetricsCalculator::default();
        let ab = c.calculate_ssim_block(&a, &b);
        prop_assert!(ab.is_finite(), "{}", ab);
        prop_assert_eq!(ab, c.calculate_ssim_block(&b, &a));
        prop_assert!(ab <= 1.0 + 1e-6);
        prop_assert!((c.calculate_ssim_block(&a, &a) - 1.0).abs() < 1e-6);
    }
}
