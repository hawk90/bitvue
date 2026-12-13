// MCP integration module tests.
//
// Rewritten in the U02 audit (#776): the previous file was written against an API that never
// existed (McpStreamInfo, McpFrameData, set_resources, ...) and was commented out of the
// build, so none of its 48 cases ever compiled. The cases below test the real conversions and
// the get_resource/list_resources lookup; the old cases' intent (selection fields, diagnostics,
// metrics, empty state, read-only snapshot, JSON round trip) is kept where the real type has it.

mod tests {
    use super::*;
    use crate::frame_identity::FrameMetadata;
    use crate::metrics_distribution::{MetricPoint, MetricSeries, MetricType};
    use crate::selection::{SpatialBlock, StreamId, UnitKey};
    use crate::timeline_lanes::{Lane, LaneType};
    use crate::{
        BitRange, ErrorBurst, FrameIndexMap, ReorderEntry, SceneChange,
    };

    const ALL_NAMES: [&str; 8] = [
        "selection_state",
        "insight_feed",
        "diagnostics",
        "metrics_summary",
        "timeline_lanes",
        "compare",
        "session_evidence",
        "compliance",
    ];

    fn frames(n: u64) -> FrameIndexMap {
        let meta: Vec<FrameMetadata> = (0..n)
            .map(|i| FrameMetadata {
                pts: Some(i * 1000),
                dts: Some(i * 1000),
            })
            .collect();
        FrameIndexMap::new(&meta)
    }

    fn insights() -> InsightFeed {
        InsightFeed::generate(&frames(2), &DiagnosticsBands::new())
    }

    fn diagnostics() -> DiagnosticsBands {
        let mut d = DiagnosticsBands::new();
        let mut scene = SceneChange::new(12, 0.75);
        scene.description = Some("cut".to_string());
        d.add_scene_change(scene);
        d.add_reorder_entry(ReorderEntry::new(3, 9000, 6000));
        d.error_bursts
            .push(ErrorBurst::new(4, 7, 2).with_error_types(vec!["crc".to_string()]));
        d
    }

    fn metrics() -> MetricsDistributionPanel {
        let mut panel = MetricsDistributionPanel::new(4);
        let mut series = MetricSeries::new(MetricType::PsnrY);
        for (i, v) in [30.0f32, 32.0, 34.0, 36.0].into_iter().enumerate() {
            series.add_point(MetricPoint::new(i, v));
        }
        panel.add_series(series);
        panel
    }

    fn lanes() -> TimelineLaneSystem {
        let mut system = TimelineLaneSystem::new(10);
        system.add_lane(Lane::new(LaneType::QpAvg));
        let mut off = Lane::new(LaneType::SliceCount);
        off.enabled = false;
        system.add_lane(off);
        system
    }

    fn compare() -> CompareWorkspace {
        CompareWorkspace::new(frames(3), frames(3), (64, 64), (32, 32))
    }

    fn full_selection() -> SelectionState {
        let mut s = SelectionState::new(StreamId::B);
        s.select_block(
            5,
            SpatialBlock {
                x: 1,
                y: 2,
                w: 3,
                h: 4,
            },
        );
        s.select_unit(UnitKey {
            stream: StreamId::B,
            unit_type: "OBU_FRAME".to_string(),
            offset: 100,
            size: 20,
        });
        s.select_syntax("obu.header".to_string(), BitRange::new(800, 808));
        s
    }

    fn with_everything() -> McpIntegration {
        let (m, l, c) = (metrics(), lanes(), compare());
        let mut mcp = McpIntegration::new(
            &full_selection(),
            &insights(),
            &diagnostics(),
            Some(&m),
            Some(&l),
            Some(&c),
        );
        mcp.resources.session_evidence = Some(McpSessionEvidence {
            bookmarks: vec![McpBookmark {
                id: "b1".to_string(),
                frame_idx: 2,
                label: "look".to_string(),
                description: None,
                timestamp: 7,
            }],
            snapshots: vec![],
        });
        mcp.resources.compliance = Some(McpCompliance {
            score: 0.5,
            violations: vec![McpViolation {
                rule_id: "R1".to_string(),
                severity: "error".to_string(),
                frame_range: Some((1, 2)),
                description: "bad".to_string(),
                evidence_pointer: "frame:1".to_string(),
            }],
            rules_checked: 2,
            rules_passed: 1,
        });
        mcp
    }

    fn minimal() -> McpIntegration {
        McpIntegration::new(
            &SelectionState::new(StreamId::A),
            &insights(),
            &DiagnosticsBands::new(),
            None,
            None,
            None,
        )
    }

    #[test]
    fn list_resources_names_every_populated_resource_in_declaration_order() {
        assert_eq!(with_everything().list_resources(), ALL_NAMES);
        assert_eq!(
            minimal().list_resources(),
            ["selection_state", "insight_feed", "diagnostics"]
        );
    }

    #[test]
    fn get_resource_is_some_exactly_for_listed_names() {
        // Metamorphic: list_resources and get_resource describe the same set, for every
        // subset of the eight resources.
        for mask in 0u16..256 {
            let mut mcp = with_everything();
            let r = &mut mcp.resources;
            let keep = |bit: u16| mask & (1 << bit) != 0;
            if !keep(0) {
                r.selection_state = None;
            }
            if !keep(1) {
                r.insight_feed = None;
            }
            if !keep(2) {
                r.diagnostics = None;
            }
            if !keep(3) {
                r.metrics_summary = None;
            }
            if !keep(4) {
                r.timeline_lanes = None;
            }
            if !keep(5) {
                r.compare = None;
            }
            if !keep(6) {
                r.session_evidence = None;
            }
            if !keep(7) {
                r.compliance = None;
            }
            let listed = mcp.list_resources();
            let expected: Vec<&str> = (0..8).filter(|b| keep(*b)).map(|b| ALL_NAMES[b as usize]).collect();
            assert_eq!(listed, expected, "mask {mask:#b}");
            for name in ALL_NAMES {
                assert_eq!(
                    mcp.get_resource(name).is_some(),
                    listed.contains(&name),
                    "mask {mask:#b}, {name}"
                );
            }
            assert!(mcp.get_resource("nonexistent").is_none());
            assert!(mcp.get_resource("").is_none());
            assert!(mcp.get_resource("Selection_State").is_none(), "names are case-sensitive");
        }
    }

    #[test]
    fn get_resource_returns_that_resource_and_matches_the_container_json() {
        let mcp = with_everything();
        let container = serde_json::to_value(&mcp.resources).unwrap();
        for name in ALL_NAMES {
            assert_eq!(
                mcp.get_resource(name).as_ref(),
                container.get(name),
                "{name} is served from its own field"
            );
        }
    }

    #[test]
    fn selection_state_carries_every_selected_field() {
        let json = with_everything().get_resource("selection_state").unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "stream": "B",
                "frame_idx": 5,
                "unit_id": "OBU_FRAME_100_20",
                "syntax_node_id": "obu.header",
                "bit_range": [800, 808],
                "spatial_block": [1, 2, 3, 4],
            })
        );
    }

    #[test]
    fn an_empty_selection_maps_to_nulls() {
        let json = minimal().get_resource("selection_state").unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "stream": "A",
                "frame_idx": null,
                "unit_id": null,
                "syntax_node_id": null,
                "bit_range": null,
                "spatial_block": null,
            })
        );
    }

    #[test]
    fn a_range_selection_reports_its_start_frame_and_no_block() {
        let mut s = SelectionState::new(StreamId::A);
        s.select_range(8, 3);
        let mcp = McpIntegration::new(&s, &insights(), &DiagnosticsBands::new(), None, None, None);
        let sel = mcp.resources.selection_state.unwrap();
        assert_eq!((sel.frame_idx, sel.spatial_block), (Some(8), None));
    }

    #[test]
    fn diagnostics_convert_every_band() {
        let d = with_everything().resources.diagnostics.unwrap();
        assert_eq!(d.error_bursts.len(), 1);
        let burst = &d.error_bursts[0];
        assert_eq!((burst.frame_range, burst.error_count), ((4, 7), 2));
        assert_eq!(burst.severity, 0.5);
        assert_eq!(burst.error_types, ["crc"]);
        let scene = &d.scene_changes[0];
        assert_eq!((scene.frame_idx, scene.confidence), (12, 0.75));
        assert_eq!(scene.description.as_deref(), Some("cut"));
        let reorder = &d.reorder_entries[0];
        assert_eq!(
            (reorder.frame_idx, reorder.pts, reorder.dts, reorder.depth),
            (3, 9000, 6000, 3000)
        );
    }

    #[test]
    fn metrics_summary_takes_stats_and_histogram_from_the_panel() {
        let mut panel = metrics();
        let expected_stats = panel.get_stats().cloned().unwrap();
        let expected_bins = panel.get_histogram().cloned().unwrap().bins;
        let summary = with_everything().resources.metrics_summary.unwrap();
        let s = &summary.stats;
        assert_eq!(s.count, 4);
        assert_eq!(
            (s.min, s.max, s.mean, s.median, s.std_dev, s.p5, s.p95),
            (
                expected_stats.min,
                expected_stats.max,
                expected_stats.mean,
                expected_stats.median,
                expected_stats.std_dev,
                expected_stats.p5,
                expected_stats.p95
            )
        );
        let bins: Vec<(f32, f32, usize)> = summary
            .histogram_bins
            .iter()
            .map(|b| (b.range_start, b.range_end, b.count))
            .collect();
        let want: Vec<(f32, f32, usize)> =
            expected_bins.iter().map(|b| (b.start, b.end, b.count)).collect();
        assert_eq!(bins, want);
        assert_eq!(bins.iter().map(|b| b.2).sum::<usize>(), 4);
        // #1053: metric_type and worst_frames are placeholders, not read from the panel.
        assert_eq!(summary.metric_type, "default");
        assert!(summary.worst_frames.is_empty());
    }

    #[test]
    fn an_empty_metrics_panel_gives_default_stats_and_no_bins() {
        let panel = MetricsDistributionPanel::new(4);
        let mcp = McpIntegration::new(
            &SelectionState::new(StreamId::A),
            &insights(),
            &DiagnosticsBands::new(),
            Some(&panel),
            None,
            None,
        );
        let summary = mcp.resources.metrics_summary.unwrap();
        assert_eq!(summary.stats.count, 0);
        assert!(summary.histogram_bins.is_empty());
    }

    #[test]
    fn timeline_lanes_copy_zoom_and_name_every_lane() {
        let t = with_everything().resources.timeline_lanes.unwrap();
        assert_eq!(t.zoom_level, lanes().zoom_level);
        // #1053: "active_lanes" lists disabled lanes too, and cursor_frame is never set.
        assert_eq!(t.active_lanes, ["QpAvg", "SliceCount"]);
        assert_eq!(t.cursor_frame, None);
    }

    #[test]
    fn compare_copies_alignment_resolution_and_diff_state() {
        let source = compare();
        let c = with_everything().resources.compare.unwrap();
        assert_eq!(c.alignment_method, source.alignment.method.display_text());
        assert_eq!(
            c.alignment_confidence,
            source.alignment.confidence().display_text()
        );
        assert_eq!(c.gap_percentage, source.alignment.gap_percentage());
        assert!(!c.resolution_compatible, "64x64 vs 32x32");
        assert_eq!(c.resolution_compatible, source.resolution_info.is_compatible());
        assert_eq!(c.diff_enabled, source.diff_enabled);
        assert_eq!(c.disable_reason, source.disable_reason);
        assert!(c.disable_reason.is_some(), "diff is disabled for mismatched sizes");
    }

    #[test]
    fn new_leaves_session_evidence_and_compliance_unset() {
        let mcp = minimal();
        assert!(mcp.resources.session_evidence.is_none());
        assert!(mcp.resources.compliance.is_none());
        assert!(mcp.resources.metrics_summary.is_none());
        assert!(mcp.resources.timeline_lanes.is_none());
        assert!(mcp.resources.compare.is_none());
    }

    #[test]
    fn unset_resources_are_omitted_from_the_json() {
        let json = serde_json::to_value(&minimal().resources).unwrap();
        let keys: Vec<&str> = json.as_object().unwrap().keys().map(String::as_str).collect();
        let mut keys = keys;
        keys.sort_unstable();
        assert_eq!(keys, ["diagnostics", "insight_feed", "selection_state"]);
    }

    #[test]
    fn the_integration_round_trips_through_json() {
        let mcp = with_everything();
        let text = serde_json::to_string(&mcp).unwrap();
        let back: McpIntegration = serde_json::from_str(&text).unwrap();
        assert_eq!(serde_json::to_string(&back).unwrap(), text);
        for name in ALL_NAMES {
            assert_eq!(back.get_resource(name), mcp.get_resource(name), "{name}");
        }
    }

    #[test]
    fn the_snapshot_does_not_follow_later_selection_changes() {
        // Read-only surface: the resources are copies taken at construction.
        let mut selection = full_selection();
        let mcp = McpIntegration::new(
            &selection,
            &insights(),
            &DiagnosticsBands::new(),
            None,
            None,
            None,
        );
        selection.select_point(99);
        assert_eq!(mcp.resources.selection_state.unwrap().frame_idx, Some(5));
    }
}
