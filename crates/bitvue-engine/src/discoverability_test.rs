// Discoverability module tests

// ============================================================================
// Fixtures
// ============================================================================
#[allow(dead_code)]
fn create_test_action() -> DiscoverableAction {
    DiscoverableAction::TimelineFrameStep
}

#[allow(dead_code)]
fn create_test_hint() -> ContextualHint {
    ContextualHint::new(
        DiscoverableAction::TimelineFrameStep,
        "Step forward one frame".to_string(),
        HintContext::Timeline,
    )
}

#[allow(dead_code)]
fn create_test_system() -> DiscoverabilitySystem {
    DiscoverabilitySystem::new()
}

// ============================================================================
// HintMode Tests
// ============================================================================
#[cfg(test)]
mod hint_mode_tests {
#[allow(unused_imports)]
    use super::*;

    #[test]
    fn test_default_is_contextual() {
        assert_eq!(HintMode::default(), HintMode::Contextual);
    }
}

// ============================================================================
// KeyboardShortcut Tests
// ============================================================================
#[cfg(test)]
mod keyboard_shortcut_tests {
#[allow(unused_imports)]
    use super::*;

    #[test]
    fn test_new_creates_shortcut() {
        let kb = KeyboardShortcut::new("Space".to_string(), vec!["Ctrl".to_string()]);
        assert_eq!(kb.key, "Space");
        assert_eq!(kb.modifiers.len(), 1);
    }

    #[test]
    fn test_simple_creates_shortcut() {
        let kb = KeyboardShortcut::simple("G".to_string());
        assert_eq!(kb.key, "G");
        assert!(kb.modifiers.is_empty());
    }

    #[test]
    fn test_format() {
        let kb = KeyboardShortcut::new("S".to_string(), vec!["Ctrl".to_string(), "Shift".to_string()]);
        assert_eq!(kb.format(), "Ctrl+Shift+S");
    }

    #[test]
    fn test_format_simple() {
        let kb = KeyboardShortcut::simple("Escape".to_string());
        assert_eq!(kb.format(), "Escape");
    }
}

// ============================================================================
// ContextualHint Tests
// ============================================================================
#[cfg(test)]
mod contextual_hint_tests {
#[allow(unused_imports)]
    use super::*;

    #[test]
    fn test_new_creates_hint() {
        let hint = create_test_hint();
        assert!(hint.available);
        assert!(hint.keyboard.is_none());
    }

    #[test]
    fn test_with_keyboard() {
        let hint = create_test_hint().with_keyboard(KeyboardShortcut::simple("G".to_string()));
        assert!(hint.keyboard.is_some());
    }

    #[test]
    fn test_unavailable() {
        let hint = create_test_hint().unavailable("File not loaded".to_string());
        assert!(!hint.available);
        assert_eq!(hint.unavailable_reason, Some("File not loaded".to_string()));
    }

    #[test]
    fn test_format() {
        let hint = create_test_hint()
            .with_keyboard(KeyboardShortcut::simple("G".to_string()))
            .with_mouse(MouseGesture::Click);
        let formatted = hint.format();
        assert!(formatted.contains("Step Frame"));
        assert!(formatted.contains("(G or Click)"));
    }
}

// ============================================================================
// DiscoverabilitySystem Tests
// ============================================================================
#[cfg(test)]
mod discoverability_system_tests {
#[allow(unused_imports)]
    use super::*;

    #[test]
    fn test_new_creates_system() {
        let system = create_test_system();
        assert_eq!(system.mode(), HintMode::Contextual);
    }

    #[test]
    fn test_set_mode() {
        let mut system = create_test_system();
        system.set_mode(HintMode::Disabled);
        assert_eq!(system.mode(), HintMode::Disabled);
    }

    #[test]
    fn test_register_hint() {
        let mut system = create_test_system();
        let hint = create_test_hint();
        system.register_hint(hint);
        assert!(system.get_hint(&create_test_action()).is_some());
    }

    #[test]
    fn test_should_show_hint_contextual() {
        let mut system = create_test_system();
        let hint = create_test_hint();
        system.register_hint(hint);
        assert!(system.should_show_hint(&create_test_action()));
    }

    #[test]
    fn test_should_show_hint_disabled() {
        let mut system = create_test_system();
        system.set_mode(HintMode::Disabled);
        let hint = create_test_hint();
        system.register_hint(hint);
        assert!(!system.should_show_hint(&create_test_action()));
    }

    #[test]
    fn test_mark_hint_seen() {
        let mut system = create_test_system();
        system.mark_hint_seen(&create_test_action());
        // After seeing, should not show if usage count is high
        for _ in 0..5 {
            system.record_action_usage(&create_test_action());
        }
        assert!(!system.should_show_hint(&create_test_action()));
    }

    #[test]
    fn test_record_action_usage() {
        let mut system = create_test_system();
        assert_eq!(system.action_usage_count(&create_test_action()), 0);
        system.record_action_usage(&create_test_action());
        assert_eq!(system.action_usage_count(&create_test_action()), 1);
    }

    #[test]
    fn test_update_hint_availability() {
        let mut system = create_test_system();
        system.register_hint(create_test_hint());
        system.update_hint_availability(&create_test_action(), false, Some("Reason".to_string()));
        let hint = system.get_hint(&create_test_action()).unwrap();
        assert!(!hint.available);
    }

    #[test]
    fn test_get_available_hints() {
        let mut system = create_test_system();
        system.register_hint(create_test_hint());
        let hints = system.get_available_hints();
        assert!(!hints.is_empty());
    }
}

// ============================================================================
// Audit U02 (#776): formatting branches, show/hide thresholds, mode filtering
// ============================================================================

#[cfg(test)]
mod audit_discoverability_tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn default_is_an_empty_contextual_system() {
        let system = DiscoverabilitySystem::default();
        assert_eq!(system.mode(), HintMode::Contextual);
        assert!(system.get_available_hints().is_empty());
        assert_eq!(system.action_usage_count(&create_test_action()), 0);
    }

    fn all_named_actions() -> Vec<(DiscoverableAction, &'static str)> {
        use DiscoverableAction::*;
        vec![
            (TimelineFrameStep, "Step Frame"),
            (TimelineFrameJump, "Jump to Frame"),
            (TimelinePan, "Pan Timeline"),
            (TimelineZoom, "Zoom Timeline"),
            (TimelineMarkerToggle, "Toggle Marker"),
            (SelectFrame, "Select Frame"),
            (SelectRange, "Select Range"),
            (SelectBlock, "Select Block"),
            (SelectionClear, "Clear Selection"),
            (OverlayToggleGrid, "Toggle Grid Overlay"),
            (OverlayToggleMv, "Toggle Motion Vectors"),
            (OverlayToggleQp, "Toggle QP Heatmap"),
            (OverlayTogglePartition, "Toggle Partition Grid"),
            (CompareSideBySide, "Side-by-Side Compare"),
            (CompareDiffHeatmap, "Diff Heatmap"),
            (ViewFitToWindow, "Fit to Window"),
            (ViewActualSize, "Actual Size"),
            (ViewZoomIn, "Zoom In"),
            (ViewZoomOut, "Zoom Out"),
            (Custom("My Action".to_string()), "My Action"),
        ]
    }

    #[test]
    fn every_action_has_its_display_name() {
        for (action, name) in all_named_actions() {
            assert_eq!(action.name(), name, "{action:?}");
        }
    }

    #[test]
    fn every_gesture_formats() {
        let mods = vec!["Ctrl".to_string(), "Shift".to_string()];
        let table = [
            (MouseGesture::Click, "Click"),
            (MouseGesture::DoubleClick, "Double Click"),
            (MouseGesture::RightClick, "Right Click"),
            (MouseGesture::MiddleClick, "Middle Click"),
            (MouseGesture::Drag, "Drag"),
            (MouseGesture::Scroll, "Scroll"),
            (MouseGesture::ClickWith(mods.clone()), "Ctrl+Shift+Click"),
            (MouseGesture::DragWith(mods), "Ctrl+Shift+Drag"),
        ];
        for (gesture, text) in table {
            assert_eq!(gesture.format(), text);
        }
        // Edge: an empty modifier list still prefixes the joiner.
        assert_eq!(MouseGesture::ClickWith(vec![]).format(), "+Click");
    }

    #[test]
    fn hint_format_covers_every_part_combination() {
        let base = || ContextualHint::new(DiscoverableAction::ViewZoomIn, "d".into(), HintContext::Player);
        let kb = KeyboardShortcut::new("=".into(), vec!["Cmd".into()]);
        assert_eq!(base().format(), "Zoom In");
        assert_eq!(base().with_keyboard(kb.clone()).format(), "Zoom In (Cmd+=)");
        assert_eq!(base().with_mouse(MouseGesture::Scroll).format(), "Zoom In (Scroll)");
        assert_eq!(
            base().with_keyboard(kb).with_mouse(MouseGesture::Scroll).format(),
            "Zoom In (Cmd+= or Scroll)"
        );
        assert_eq!(base().unavailable("no stream".into()).format(), "Zoom In - no stream");
        let mut no_reason = base();
        no_reason.available = false;
        assert_eq!(no_reason.format(), "Zoom In - Unavailable");
    }

    #[test]
    fn an_unavailable_hint_is_never_shown_contextually() {
        let mut system = DiscoverabilitySystem::new();
        system.register_hint(create_test_hint().unavailable("no decoder".into()));
        assert!(!system.should_show_hint(&create_test_action()));
        assert!(system.get_available_hints().is_empty());
        // OnDemand lists it anyway: the user asked for all hints.
        system.set_mode(HintMode::OnDemand);
        assert_eq!(system.get_available_hints().len(), 1);
    }

    #[test]
    fn a_seen_hint_hides_at_the_third_use() {
        let mut system = DiscoverabilitySystem::new();
        let action = create_test_action();
        system.register_hint(create_test_hint());
        system.mark_hint_seen(&action);
        for used in 0..3 {
            assert!(system.should_show_hint(&action), "seen, used {used} times");
            system.record_action_usage(&action);
        }
        assert!(!system.should_show_hint(&action), "seen and used 3 times");
        system.reset_usage_stats();
        assert!(system.should_show_hint(&action));
        assert_eq!(system.action_usage_count(&action), 0);
    }

    #[test]
    fn an_unseen_hint_shows_however_often_the_action_was_used() {
        let mut system = DiscoverabilitySystem::new();
        let action = create_test_action();
        system.register_hint(create_test_hint());
        for _ in 0..10 {
            system.record_action_usage(&action);
        }
        assert!(system.should_show_hint(&action));
        system.mark_hint_seen(&action);
        assert!(!system.should_show_hint(&action));
        system.reset_seen_hints();
        assert!(system.should_show_hint(&action));
    }

    #[test]
    fn updating_an_unregistered_action_does_nothing() {
        let mut system = DiscoverabilitySystem::new();
        system.update_hint_availability(&DiscoverableAction::ViewZoomOut, false, Some("x".into()));
        assert!(system.get_hint(&DiscoverableAction::ViewZoomOut).is_none());
        assert!(!system.should_show_hint(&DiscoverableAction::ViewZoomOut));
    }

    #[test]
    fn availability_round_trips_and_clears_the_reason() {
        let mut system = DiscoverabilitySystem::new();
        let action = create_test_action();
        system.register_hint(create_test_hint());
        system.update_hint_availability(&action, false, Some("busy".into()));
        assert_eq!(system.get_hint(&action).unwrap().format(), "Step Frame - busy");
        system.update_hint_availability(&action, true, None);
        let hint = system.get_hint(&action).unwrap();
        assert!(hint.available && hint.unavailable_reason.is_none());
    }

    #[test]
    fn context_hints_filter_by_context() {
        let mut system = DiscoverabilitySystem::new();
        system.register_hint(create_test_hint());
        system.register_hint(ContextualHint::new(
            DiscoverableAction::ViewZoomIn,
            "z".into(),
            HintContext::Custom("Hex".into()),
        ));
        assert_eq!(system.get_context_hints(&HintContext::Custom("Hex".into())).len(), 1);
        assert_eq!(system.get_context_hints(&HintContext::Custom("hex".into())).len(), 0);
        assert_eq!(system.get_context_hints(&HintContext::Global).len(), 0);
    }

    #[test]
    fn usage_counter_saturating_edge_is_a_debug_overflow() {
        // record_action_usage uses `+= 1` on a u32: at u32::MAX it panics in debug builds
        // (wraps in release). Pinned as current behaviour; 4 billion uses is not reachable in a
        // session, so no issue is filed for it.
        let mut system = DiscoverabilitySystem::new();
        let action = create_test_action();
        system.action_usage_count.insert(action.clone(), u32::MAX - 1);
        system.record_action_usage(&action);
        assert_eq!(system.action_usage_count(&action), u32::MAX);
        let overflow = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            system.record_action_usage(&action)
        }));
        assert_eq!(overflow.is_err(), cfg!(debug_assertions));
    }

    proptest! {
        #[test]
        fn available_hints_follow_the_mode(
            seen in prop::collection::vec(any::<bool>(), 20),
            uses in prop::collection::vec(0u32..6, 20),
            available in prop::collection::vec(any::<bool>(), 20),
        ) {
            // Differential: get_available_hints against should_show_hint per action, per mode.
            let mut system = DiscoverabilitySystem::new();
            for (i, (action, _)) in all_named_actions().into_iter().enumerate() {
                let mut hint = ContextualHint::new(action.clone(), "d".into(), HintContext::Global);
                hint.available = available[i];
                system.register_hint(hint);
                if seen[i] {
                    system.mark_hint_seen(&action);
                }
                for _ in 0..uses[i] {
                    system.record_action_usage(&action);
                }
            }
            for mode in [HintMode::Contextual, HintMode::OnDemand, HintMode::Disabled] {
                system.set_mode(mode);
                prop_assert_eq!(system.mode(), mode);
                let shown: std::collections::HashSet<_> =
                    system.get_available_hints().into_iter().map(|h| h.action.clone()).collect();
                for (i, (action, _)) in all_named_actions().into_iter().enumerate() {
                    let expected_show = mode == HintMode::Contextual
                        && available[i]
                        && (!seen[i] || uses[i] < 3);
                    prop_assert_eq!(system.should_show_hint(&action), expected_show);
                    let expected_listed = match mode {
                        HintMode::Disabled => false,
                        HintMode::OnDemand => true,
                        HintMode::Contextual => expected_show,
                    };
                    prop_assert_eq!(shown.contains(&action), expected_listed);
                }
            }
        }
    }
}
