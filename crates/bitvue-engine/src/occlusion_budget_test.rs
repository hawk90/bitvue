// Occlusion budget tests (#573): stacking order, alpha adjustment, budget limits, stats.
//
// Replaces an older file written against an API this module never had (it was not compiled).

use super::*;
use proptest::prelude::*;

const ALL_BUILTIN: [OverlayLayer; 9] = [
    OverlayLayer::BaseFrame,
    OverlayLayer::Grid,
    OverlayLayer::MotionVectors,
    OverlayLayer::QpHeatmap,
    OverlayLayer::PartitionGrid,
    OverlayLayer::DiffHeatmap,
    OverlayLayer::ReferenceIndicators,
    OverlayLayer::SelectionHighlight,
    OverlayLayer::DebugInfo,
];

fn budget_with(layers: &[OverlayLayer]) -> OcclusionBudget {
    let mut b = OcclusionBudget::new();
    for l in layers {
        b.register_overlay(OverlayConfig::new(l.clone()));
    }
    b
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-6
}

// ---------------------------------------------------------------------------
// Layer defaults
// ---------------------------------------------------------------------------

#[test]
fn layer_names_priorities_and_alphas() {
    let table = [
        (OverlayLayer::BaseFrame, "Base Frame", 0, 1.0),
        (OverlayLayer::DiffHeatmap, "Diff Heatmap", 10, 0.7),
        (OverlayLayer::QpHeatmap, "QP Heatmap", 20, 0.6),
        (OverlayLayer::PartitionGrid, "Partition Grid", 30, 0.8),
        (OverlayLayer::Grid, "Grid", 40, 0.5),
        (OverlayLayer::MotionVectors, "Motion Vectors", 50, 0.9),
        (OverlayLayer::ReferenceIndicators, "Reference Indicators", 60, 0.8),
        (OverlayLayer::SelectionHighlight, "Selection Highlight", 70, 0.5),
        (OverlayLayer::DebugInfo, "Debug Info", 80, 0.9),
        (OverlayLayer::Custom("Heat".into()), "Heat", 50, 0.7),
    ];
    for (layer, name, priority, alpha) in table {
        assert_eq!(layer.name(), name);
        assert_eq!(layer.default_priority(), priority, "{name}");
        assert!(close(layer.default_alpha(), alpha), "{name}");
        let c = OverlayConfig::new(layer.clone());
        assert_eq!(c.priority, priority);
        assert!(close(c.alpha, alpha));
        assert!(c.visible && !c.critical);
        assert_eq!(c.blend_mode, BlendMode::Normal);
    }
}

#[test]
fn config_alpha_is_clamped_at_both_ends() {
    for (input, want) in [(-0.5, 0.0), (0.0, 0.0), (0.4, 0.4), (1.0, 1.0), (1.5, 1.0)] {
        let c = OverlayConfig::new(OverlayLayer::Grid).with_alpha(input);
        assert!(close(c.alpha, want), "{input}");
    }
}

#[test]
fn config_builders_and_set_visible() {
    let mut c = OverlayConfig::new(OverlayLayer::Grid)
        .with_priority(7)
        .with_blend_mode(BlendMode::Screen)
        .critical();
    assert_eq!(c.priority, 7);
    assert_eq!(c.blend_mode, BlendMode::Screen);
    assert!(c.critical);
    c.set_visible(false);
    assert!(!c.visible);
    c.set_visible(true);
    assert!(c.visible);
}

// ---------------------------------------------------------------------------
// Registration, show/hide, setters on present and absent layers
// ---------------------------------------------------------------------------

#[test]
fn operations_on_an_unregistered_layer_change_nothing() {
    let mut b = budget_with(&[OverlayLayer::Grid]);
    let absent = OverlayLayer::Custom("missing".into());
    b.show_overlay(&absent);
    b.hide_overlay(&absent);
    b.set_priority(&absent, 1);
    b.set_alpha(&absent, 0.1);
    assert!(b.get_overlay(&absent).is_none());
    assert!(b.get_overlay_mut(&absent).is_none());
    assert_eq!(b.overlay_count(), 1);
    let grid = b.get_overlay(&OverlayLayer::Grid).unwrap();
    assert_eq!(grid.priority, 40);
    assert!(close(grid.alpha, 0.5));
}

#[test]
fn show_hide_priority_and_alpha_on_a_registered_layer() {
    let mut b = budget_with(&[OverlayLayer::Grid, OverlayLayer::QpHeatmap]);
    b.hide_overlay(&OverlayLayer::Grid);
    assert_eq!(b.visible_count(), 1);
    b.show_overlay(&OverlayLayer::Grid);
    assert_eq!(b.visible_count(), 2);
    b.set_priority(&OverlayLayer::Grid, 5);
    b.set_alpha(&OverlayLayer::Grid, 3.0);
    let g = b.get_overlay(&OverlayLayer::Grid).unwrap();
    assert_eq!(g.priority, 5);
    assert!(close(g.alpha, 1.0));
    b.set_alpha(&OverlayLayer::Grid, -1.0);
    assert!(close(b.get_overlay(&OverlayLayer::Grid).unwrap().alpha, 0.0));
    b.get_overlay_mut(&OverlayLayer::Grid).unwrap().critical = true;
    assert!(b.get_overlay(&OverlayLayer::Grid).unwrap().critical);
}

#[test]
fn registering_the_same_layer_twice_replaces_it() {
    let mut b = OcclusionBudget::new();
    b.register_overlay(OverlayConfig::new(OverlayLayer::Grid).with_priority(1));
    b.register_overlay(OverlayConfig::new(OverlayLayer::Grid).with_priority(2));
    assert_eq!(b.overlay_count(), 1);
    assert_eq!(b.get_overlay(&OverlayLayer::Grid).unwrap().priority, 2);
    b.clear();
    assert_eq!(b.overlay_count(), 0);
    assert!(b.get_visible_stack().is_empty());
}

// ---------------------------------------------------------------------------
// Stacking order
// ---------------------------------------------------------------------------

#[test]
fn visible_stack_is_sorted_by_priority_and_skips_hidden() {
    let mut b = budget_with(&ALL_BUILTIN);
    b.hide_overlay(&OverlayLayer::Grid);
    let order: Vec<u32> = b.get_visible_stack().iter().map(|c| c.priority).collect();
    assert_eq!(order, vec![0, 10, 20, 30, 50, 60, 70, 80]);
    assert!(b
        .get_visible_stack()
        .iter()
        .all(|c| c.layer != OverlayLayer::Grid));
}

// ---------------------------------------------------------------------------
// Compositing stack alpha adjustment
// ---------------------------------------------------------------------------

#[test]
fn compositing_empty_and_single_overlay_keep_alpha() {
    let b = OcclusionBudget::default();
    assert!(b.get_compositing_stack().is_empty());
    let b = budget_with(&[OverlayLayer::Grid]);
    let stack = b.get_compositing_stack();
    assert_eq!(stack.len(), 1);
    assert!(close(stack[0].alpha, 0.5));
}

#[test]
fn compositing_scales_non_critical_alpha_by_one_over_sqrt_n() {
    // Four overlays: factor 1/2. Grid 0.5 -> 0.25, QP 0.6 -> 0.3, MV 0.9 critical stays,
    // Selection 0.5 -> 0.25.
    let mut b = budget_with(&[
        OverlayLayer::Grid,
        OverlayLayer::QpHeatmap,
        OverlayLayer::SelectionHighlight,
    ]);
    b.register_overlay(OverlayConfig::new(OverlayLayer::MotionVectors).critical());
    let alphas: Vec<(u32, f32)> = b
        .get_compositing_stack()
        .iter()
        .map(|c| (c.priority, c.alpha))
        .collect();
    let want = [(20, 0.3), (40, 0.25), (50, 0.9), (70, 0.25)];
    assert_eq!(alphas.len(), want.len());
    for ((p, a), (wp, wa)) in alphas.iter().zip(want) {
        assert_eq!(*p, wp);
        assert!(close(*a, wa), "priority {p}: {a}");
    }
    // The stored configs are not modified.
    assert!(close(b.get_overlay(&OverlayLayer::Grid).unwrap().alpha, 0.5));
}

#[test]
fn compositing_alpha_floor_is_one_tenth() {
    let mut b = OcclusionBudget::new();
    b.register_overlay(OverlayConfig::new(OverlayLayer::Grid).with_alpha(0.05));
    b.register_overlay(OverlayConfig::new(OverlayLayer::QpHeatmap).with_alpha(0.0));
    for c in b.get_compositing_stack() {
        assert!(close(c.alpha, 0.1), "{:?}", c.layer);
    }
}

#[test]
fn compositing_without_auto_adjust_keeps_alpha() {
    let mut b = budget_with(&ALL_BUILTIN);
    b.set_auto_adjust_alpha(false);
    for c in b.get_compositing_stack() {
        assert!(close(c.alpha, c.layer.default_alpha()), "{:?}", c.layer);
    }
}

// ---------------------------------------------------------------------------
// Budget limit
// ---------------------------------------------------------------------------

#[test]
fn no_limit_never_exceeds() {
    let b = budget_with(&ALL_BUILTIN);
    assert!(!b.would_exceed_budget(&OverlayLayer::Custom("new".into())));
    assert!(!OcclusionStats::from_budget(&b).at_budget_limit);
}

#[test]
fn limit_boundaries() {
    let mut b = budget_with(&[OverlayLayer::Grid, OverlayLayer::QpHeatmap]);
    b.hide_overlay(&OverlayLayer::QpHeatmap);
    let new = OverlayLayer::DebugInfo;

    // One visible, limit 2: below the limit.
    b.set_max_overlays(2);
    assert!(!b.would_exceed_budget(&new));
    assert!(!OcclusionStats::from_budget(&b).at_budget_limit);
    // A hidden registered layer counts as new.
    assert!(!b.would_exceed_budget(&OverlayLayer::QpHeatmap));

    // One visible, limit 1: exactly at the limit.
    b.set_max_overlays(1);
    assert!(b.would_exceed_budget(&new));
    assert!(b.would_exceed_budget(&OverlayLayer::QpHeatmap));
    // An already visible layer never exceeds.
    assert!(!b.would_exceed_budget(&OverlayLayer::Grid));
    assert!(OcclusionStats::from_budget(&b).at_budget_limit);

    // Limit 0 with nothing visible.
    b.hide_overlay(&OverlayLayer::Grid);
    b.set_max_overlays(0);
    assert!(b.would_exceed_budget(&new));
    assert!(OcclusionStats::from_budget(&b).at_budget_limit);
}

// ---------------------------------------------------------------------------
// Critical overlays and stats
// ---------------------------------------------------------------------------

#[test]
fn critical_overlays_are_only_the_visible_ones() {
    let mut b = OcclusionBudget::new();
    b.register_overlay(OverlayConfig::new(OverlayLayer::Grid).critical());
    b.register_overlay(OverlayConfig::new(OverlayLayer::DebugInfo).critical());
    b.register_overlay(OverlayConfig::new(OverlayLayer::QpHeatmap));
    b.hide_overlay(&OverlayLayer::DebugInfo);
    let critical = b.get_critical_overlays();
    assert_eq!(critical.len(), 1);
    assert_eq!(critical[0].layer, OverlayLayer::Grid);
}

#[test]
fn stats_for_empty_and_populated_budgets() {
    let s = OcclusionStats::from_budget(&OcclusionBudget::new());
    assert_eq!((s.total_overlays, s.visible_overlays, s.critical_overlays), (0, 0, 0));
    assert_eq!(s.average_alpha, 0.0);
    assert!(!s.at_budget_limit);

    let mut b = budget_with(&[OverlayLayer::Grid, OverlayLayer::QpHeatmap]);
    b.register_overlay(OverlayConfig::new(OverlayLayer::DebugInfo).critical());
    b.hide_overlay(&OverlayLayer::QpHeatmap);
    let s = OcclusionStats::from_budget(&b);
    assert_eq!((s.total_overlays, s.visible_overlays, s.critical_overlays), (3, 2, 1));
    // Average of the stored (unadjusted) alphas of visible overlays: (0.5 + 0.9) / 2.
    assert!(close(s.average_alpha, 0.7));
}

#[test]
fn serde_round_trip_keeps_settings() {
    let mut b = budget_with(&[OverlayLayer::Grid, OverlayLayer::QpHeatmap]);
    b.set_max_overlays(1);
    b.set_auto_adjust_alpha(false);
    let json = serde_json::to_string(&b).unwrap();
    let back: OcclusionBudget = serde_json::from_str(&json).unwrap();
    assert_eq!(back.overlay_count(), 2);
    assert!(back.would_exceed_budget(&OverlayLayer::DebugInfo));
    // auto_adjust_alpha = false survived: stored alphas come back unscaled, QP (20) first.
    let stack = back.get_compositing_stack();
    assert_eq!(stack[0].layer, OverlayLayer::QpHeatmap);
    assert!(close(stack[0].alpha, 0.6));
    assert!(close(stack[1].alpha, 0.5));
}

#[test]
fn equal_priorities_stack_in_layer_order_every_time() {
    // #878: MotionVectors and Custom are both 50, and the order followed HashMap iteration.
    // Ties go by layer: built-in layers in declaration order, then Custom layers by name.
    let layers = [
        OverlayLayer::Custom("b".into()),
        OverlayLayer::MotionVectors,
        OverlayLayer::Custom("a".into()),
        OverlayLayer::Grid,
    ];
    for _ in 0..50 {
        let mut b = budget_with(&layers);
        b.register_overlay(OverlayConfig::new(OverlayLayer::DebugInfo).with_priority(50).critical());
        b.register_overlay(OverlayConfig::new(OverlayLayer::BaseFrame).critical());
        let stack: Vec<OverlayLayer> = b.get_visible_stack().iter().map(|c| c.layer.clone()).collect();
        assert_eq!(
            stack,
            vec![
                OverlayLayer::BaseFrame,
                OverlayLayer::Grid,
                OverlayLayer::MotionVectors,
                OverlayLayer::DebugInfo,
                OverlayLayer::Custom("a".into()),
                OverlayLayer::Custom("b".into()),
            ]
        );
        let critical: Vec<OverlayLayer> = b
            .get_critical_overlays()
            .iter()
            .map(|c| c.layer.clone())
            .collect();
        assert_eq!(critical, vec![OverlayLayer::BaseFrame, OverlayLayer::DebugInfo]);
    }
}

#[test]
fn serde_round_trip_with_custom_layers() {
    // #878: a Custom(String) map key failed with 'key must be a string'.
    let mut b = budget_with(&[OverlayLayer::Custom("Heat".into()), OverlayLayer::Grid]);
    b.register_overlay(OverlayConfig::new(OverlayLayer::Custom("Zones".into())).with_priority(5));
    b.hide_overlay(&OverlayLayer::Grid);
    let json = serde_json::to_string(&b).unwrap();
    // Overlays are written in stacking order, so the output does not depend on the hash seed.
    assert_eq!(json, serde_json::to_string(&b.clone()).unwrap());
    let back: OcclusionBudget = serde_json::from_str(&json).unwrap();
    assert_eq!(back.overlay_count(), 3);
    let layers = |b: &OcclusionBudget| -> Vec<(OverlayLayer, u32, bool)> {
        let mut all: Vec<_> = b
            .overlays
            .values()
            .map(|c| (c.layer.clone(), c.priority, c.visible))
            .collect();
        all.sort_by(|x, y| x.0.cmp(&y.0));
        all
    };
    assert_eq!(layers(&back), layers(&b));
    // A repeated layer in the input keeps the last one, like register_overlay.
    let dup = r#"{"overlays":[
        {"layer":"Grid","priority":1,"alpha":0.5,"blend_mode":"Normal","visible":true,"critical":false},
        {"layer":"Grid","priority":2,"alpha":0.5,"blend_mode":"Normal","visible":true,"critical":false}
    ],"max_overlays":null,"auto_adjust_alpha":true}"#;
    let back: OcclusionBudget = serde_json::from_str(dup).unwrap();
    assert_eq!(back.overlay_count(), 1);
    assert_eq!(back.get_overlay(&OverlayLayer::Grid).unwrap().priority, 2);
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 128, failure_persistence: None, ..ProptestConfig::default() })]

    /// Stacking is a strict order on (priority, layer) and does not depend on registration order
    /// or on the map's hash seed; a JSON round trip gives the same stack.
    #[test]
    fn prop_stack_order_is_total_and_survives_serde(
        spec in proptest::collection::vec((0usize..12, 45u32..52), 0..12),
    ) {
        let layer = |i: usize| match i {
            9 => OverlayLayer::Custom("x".into()),
            10 => OverlayLayer::Custom("y".into()),
            11 => OverlayLayer::Custom(String::new()),
            _ => ALL_BUILTIN[i].clone(),
        };
        let mut fwd = OcclusionBudget::new();
        for &(i, p) in &spec {
            fwd.register_overlay(OverlayConfig::new(layer(i)).with_priority(p));
        }
        // Same final configs, registered in reverse with duplicates dropped.
        let mut seen = std::collections::HashSet::new();
        let mut rev = OcclusionBudget::new();
        for &(i, p) in spec.iter().rev() {
            if seen.insert(i) {
                rev.register_overlay(OverlayConfig::new(layer(i)).with_priority(p));
            }
        }
        let key = |b: &OcclusionBudget| -> Vec<(u32, OverlayLayer)> {
            b.get_visible_stack().iter().map(|c| (c.priority, c.layer.clone())).collect()
        };
        let stack = key(&fwd);
        prop_assert!(stack.windows(2).all(|w| w[0] < w[1]));
        prop_assert_eq!(&stack, &key(&rev));
        let back: OcclusionBudget = serde_json::from_str(&serde_json::to_string(&fwd).unwrap()).unwrap();
        prop_assert_eq!(&stack, &key(&back));
    }

    /// For any registration: the visible stack is priority-sorted, compositing keeps the same
    /// layers in the same order, non-critical alphas only go down (or up to the 0.1 floor),
    /// critical alphas are untouched, and every alpha stays in [0, 1].
    #[test]
    fn prop_compositing_invariants(
        spec in proptest::collection::vec((0usize..9, 0u32..100, 0.0f32..=1.0, any::<bool>(), any::<bool>()), 0..9),
        auto in any::<bool>(),
    ) {
        let mut b = OcclusionBudget::new();
        b.set_auto_adjust_alpha(auto);
        for (i, p, a, critical, visible) in spec {
            let mut c = OverlayConfig::new(ALL_BUILTIN[i].clone()).with_priority(p).with_alpha(a);
            c.critical = critical;
            c.visible = visible;
            b.register_overlay(c);
        }
        let visible = b.get_visible_stack();
        prop_assert!(visible.windows(2).all(|w| w[0].priority <= w[1].priority));
        prop_assert_eq!(visible.len(), b.visible_count());
        let comp = b.get_compositing_stack();
        prop_assert_eq!(comp.len(), visible.len());
        for (c, v) in comp.iter().zip(&visible) {
            prop_assert_eq!(c.priority, v.priority);
            prop_assert!((0.0..=1.0).contains(&c.alpha));
            if c.critical || !auto || comp.len() < 2 {
                prop_assert_eq!(c.alpha, v.alpha);
            } else {
                prop_assert!(c.alpha <= v.alpha.max(0.1) + 1e-6);
                prop_assert!(c.alpha >= 0.1 - 1e-6);
            }
        }
    }
}
