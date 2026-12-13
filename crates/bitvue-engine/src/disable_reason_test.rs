// Disable Reason Matrix module tests

// ============================================================================
// Fixtures
// ============================================================================
#[allow(dead_code)]
fn create_test_reason() -> DisableReason {
    DisableReason::MissingDependency("decoder".to_string())
}

#[allow(dead_code)]
fn create_test_feature_id() -> FeatureId {
    FeatureId::TimelinePanel
}

#[allow(dead_code)]
fn create_test_matrix() -> DisableReasonMatrix {
    DisableReasonMatrix::new()
}

// ============================================================================
// DisableReason Tests
// ============================================================================
#[cfg(test)]
mod disable_reason_tests {
#[allow(unused_imports)]
    use super::*;

    #[test]
    fn test_missing_dependency_description() {
        let reason = DisableReason::MissingDependency("libavcodec".to_string());
        assert!(reason.description().contains("Missing dependency"));
        assert!(reason.description().contains("libavcodec"));
    }

    #[test]
    fn test_invalid_stream_description() {
        let reason = DisableReason::InvalidStream("no frames".to_string());
        assert!(reason.description().contains("Invalid stream"));
    }

    #[test]
    fn test_label() {
        assert_eq!(DisableReason::MissingDependency("x".to_string()).label(), "Missing Dependency");
        assert_eq!(DisableReason::InvalidStream("x".to_string()).label(), "Invalid Stream");
    }
}

// ============================================================================
// FeatureId Tests
// ============================================================================
#[cfg(test)]
mod feature_id_tests {
#[allow(unused_imports)]
    use super::*;

    #[test]
    fn test_feature_id_names() {
        assert_eq!(FeatureId::TimelinePanel.name(), "Timeline Panel");
        assert_eq!(FeatureId::PlayerOverlayQp.name(), "QP Heatmap Overlay");
        assert_eq!(FeatureId::Custom("Custom Feature".to_string()).name(), "Custom Feature");
    }
}

// ============================================================================
// DisableReasonMatrix Tests
// ============================================================================
#[cfg(test)]
mod matrix_tests {
#[allow(unused_imports)]
    use super::*;

    #[test]
    fn test_new_all_enabled() {
        let matrix = create_test_matrix();
        assert!(matrix.is_enabled(&FeatureId::TimelinePanel));
        assert!(matrix.is_enabled(&FeatureId::PlayerPanel));
    }

    #[test]
    fn test_disable_feature() {
        let mut matrix = create_test_matrix();
        matrix.disable(FeatureId::TimelinePanel, create_test_reason());
        assert!(matrix.is_disabled(&FeatureId::TimelinePanel));
    }

    #[test]
    fn test_enable_feature() {
        let mut matrix = create_test_matrix();
        matrix.disable(FeatureId::TimelinePanel, create_test_reason());
        matrix.enable(FeatureId::TimelinePanel);
        assert!(matrix.is_enabled(&FeatureId::TimelinePanel));
    }

    #[test]
    fn test_disabled_features() {
        let mut matrix = create_test_matrix();
        matrix.disable(FeatureId::TimelinePanel, create_test_reason());
        matrix.disable(FeatureId::PlayerPanel, DisableReason::InvalidStream("x".to_string()));
        assert_eq!(matrix.disabled_features().len(), 2);
    }

    #[test]
    fn test_enabled_features() {
        let mut matrix = create_test_matrix();
        matrix.disable(FeatureId::TimelinePanel, create_test_reason());
        assert_eq!(matrix.enabled_features().len(), 0); // Only TimelinePanel disabled
    }

    #[test]
    fn test_clear() {
        let mut matrix = create_test_matrix();
        matrix.disable(FeatureId::TimelinePanel, create_test_reason());
        matrix.clear();
        assert!(matrix.is_enabled(&FeatureId::TimelinePanel));
    }

    #[test]
    fn test_disabled_count() {
        let mut matrix = create_test_matrix();
        assert_eq!(matrix.disabled_count(), 0);
        matrix.disable(FeatureId::TimelinePanel, create_test_reason());
        matrix.disable(FeatureId::PlayerPanel, create_test_reason());
        assert_eq!(matrix.disabled_count(), 2);
    }

    #[test]
    fn test_enabled_count() {
        let matrix = create_test_matrix();
        assert_eq!(matrix.enabled_count(), 0); // No features registered
    }
}

// ============================================================================
// Audit U02 (#776): every variant's text, explicit vs default entries
// ============================================================================

#[cfg(test)]
mod audit_disable_reason_tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn default_is_an_empty_matrix() {
        let m = DisableReasonMatrix::default();
        assert_eq!((m.enabled_count(), m.disabled_count()), (0, 0));
        assert!(m.is_enabled(&FeatureId::HexPanel));
    }

    #[test]
    fn every_reason_has_its_label_and_prefixed_description() {
        let table = [
            (DisableReason::MissingDependency("x".into()), "Missing Dependency", "Missing dependency: x"),
            (DisableReason::InvalidStream("x".into()), "Invalid Stream", "Invalid stream: x"),
            (DisableReason::UnsupportedCodecFeature("x".into()), "Unsupported Feature", "Unsupported codec feature: x"),
            (DisableReason::ConfigurationIssue("x".into()), "Configuration Issue", "Configuration issue: x"),
            (DisableReason::InsufficientData("x".into()), "Insufficient Data", "Insufficient data: x"),
            (DisableReason::ResourceLimitation("x".into()), "Resource Limited", "Resource limitation: x"),
        ];
        for (reason, label, description) in table {
            assert_eq!((reason.label(), reason.description().as_str()), (label, description));
        }
        assert_eq!(DisableReason::InvalidStream(String::new()).description(), "Invalid stream: ");
    }

    #[test]
    fn every_feature_has_its_display_name() {
        use FeatureId::*;
        let table = [
            (TimelinePanel, "Timeline Panel"),
            (TimelineMarkers, "Timeline Markers"),
            (TimelineJumpControls, "Timeline Jump Controls"),
            (PlayerPanel, "Player Panel"),
            (PlayerOverlayGrid, "Grid Overlay"),
            (PlayerOverlayMv, "Motion Vector Overlay"),
            (PlayerOverlayQp, "QP Heatmap Overlay"),
            (PlayerOverlayPartition, "Partition Overlay"),
            (ComparePanel, "Compare Panel"),
            (CompareSideBySide, "Side-by-Side Compare"),
            (CompareDiffHeatmap, "Diff Heatmap"),
            (MetricsPanel, "Metrics Panel"),
            (MetricsPsnr, "PSNR Metrics"),
            (MetricsSsim, "SSIM Metrics"),
            (MetricsVmaf, "VMAF Metrics"),
            (TreePanel, "Tree Panel"),
            (TreeObuView, "OBU Tree View"),
            (TreeSyntaxView, "Syntax Tree View"),
            (HexPanel, "Hex Panel"),
            (BitPanel, "Bit Panel"),
            (Custom("Mine".into()), "Mine"),
        ];
        for (feature, name) in table {
            assert_eq!(feature.name(), name);
        }
    }

    #[test]
    fn enabled_lists_hold_only_explicitly_enabled_features() {
        // A feature never mentioned is enabled (is_enabled) but is not in enabled_features()
        // or enabled_count(): those count explicit entries only.
        let mut m = DisableReasonMatrix::new();
        m.enable(FeatureId::HexPanel);
        m.disable(FeatureId::BitPanel, DisableReason::InvalidStream("empty".into()));
        assert!(m.is_enabled(&FeatureId::TreePanel));
        assert_eq!(m.enabled_features(), [&FeatureId::HexPanel]);
        assert_eq!((m.enabled_count(), m.disabled_count()), (1, 1));
        assert_eq!(m.disabled_features(), [(&FeatureId::BitPanel, &DisableReason::InvalidStream("empty".into()))]);
    }

    #[test]
    fn remove_and_clear_revert_to_the_default_enabled_state() {
        let mut m = DisableReasonMatrix::new();
        m.disable(FeatureId::HexPanel, DisableReason::ResourceLimitation("ram".into()));
        m.remove(&FeatureId::HexPanel);
        assert!(m.is_enabled(&FeatureId::HexPanel));
        assert_eq!(m.enabled_count(), 0, "removed, not explicitly enabled");
        m.disable(FeatureId::BitPanel, DisableReason::ResourceLimitation("ram".into()));
        m.clear();
        assert_eq!((m.enabled_count(), m.disabled_count()), (0, 0));
        assert!(m.get_disable_reason(&FeatureId::BitPanel).is_none());
    }

    #[derive(Debug, Clone)]
    enum Op {
        Disable(u8),
        Enable(u8),
        Remove(u8),
        Clear,
    }

    fn feature(i: u8) -> FeatureId {
        FeatureId::Custom(format!("f{i}"))
    }

    proptest! {
        #[test]
        fn matrix_matches_a_map_model(ops in prop::collection::vec(prop_oneof![
            (0u8..6).prop_map(Op::Disable),
            (0u8..6).prop_map(Op::Enable),
            (0u8..6).prop_map(Op::Remove),
            Just(Op::Clear),
        ], 0..40)) {
            let mut m = DisableReasonMatrix::new();
            let mut model: std::collections::HashMap<u8, Option<String>> = Default::default();
            for op in ops {
                match op {
                    Op::Disable(i) => {
                        m.disable(feature(i), DisableReason::InsufficientData(format!("r{i}")));
                        model.insert(i, Some(format!("r{i}")));
                    }
                    Op::Enable(i) => {
                        m.enable(feature(i));
                        model.insert(i, None);
                    }
                    Op::Remove(i) => {
                        m.remove(&feature(i));
                        model.remove(&i);
                    }
                    Op::Clear => {
                        m.clear();
                        model.clear();
                    }
                }
                for i in 0u8..6 {
                    let want = model.get(&i).cloned().flatten();
                    prop_assert_eq!(m.is_disabled(&feature(i)), want.is_some());
                    prop_assert_eq!(m.is_enabled(&feature(i)), want.is_none());
                    prop_assert_eq!(
                        m.get_disable_reason(&feature(i)).cloned(),
                        want.map(DisableReason::InsufficientData)
                    );
                }
                prop_assert_eq!(m.disabled_count(), model.values().filter(|r| r.is_some()).count());
                prop_assert_eq!(m.enabled_count(), model.values().filter(|r| r.is_none()).count());
                prop_assert_eq!(m.disabled_features().len() + m.enabled_features().len(), model.len());
            }
        }
    }
}
