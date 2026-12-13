// Selection module tests
//
// Per generate-tests skill: Arrange-Act-Assert pattern with fixtures
// and edge case coverage.

use super::*;
use crate::{BitRange, StreamId, SyntaxNodeId, UnitKey};

// ============================================================================
// Fixtures
// ============================================================================

/// Create a test selection state
fn create_test_selection(stream_id: StreamId) -> SelectionState {
    SelectionState::new(stream_id)
}

/// Create a test spatial block
fn create_test_block() -> SpatialBlock {
    SpatialBlock {
        x: 10,
        y: 20,
        w: 32,
        h: 32,
    }
}

/// Create a test unit key
fn create_test_unit_key() -> UnitKey {
    UnitKey {
        stream: StreamId::A,
        unit_type: "OBU_FRAME".to_string(),
        offset: 1000,
        size: 500,
    }
}

/// Create a test syntax node ID
fn create_test_syntax_node_id() -> SyntaxNodeId {
    "test_node_1".to_string()
}

/// Create a test bit range
fn create_test_bit_range() -> BitRange {
    BitRange::new(1000, 1100)
}

// ============================================================================
// StreamId Tests
// ============================================================================

#[cfg(test)]
mod stream_id_tests {
    use super::*;

    #[test]
    fn test_stream_id_a_exists() {
        // A is its own value and serializes under its own name
        assert_ne!(StreamId::A, StreamId::B);
        assert_eq!(serde_json::to_string(&StreamId::A).unwrap(), "\"A\"");
    }

    #[test]
    fn test_stream_id_b_exists() {
        assert_ne!(StreamId::B, StreamId::A);
        assert_eq!(serde_json::to_string(&StreamId::B).unwrap(), "\"B\"");
        let back: StreamId = serde_json::from_str("\"B\"").unwrap();
        assert_eq!(back, StreamId::B);
    }
}

// ============================================================================
// FrameKey Tests
// ============================================================================

#[cfg(test)]
mod frame_key_tests {
    use super::*;

    #[test]
    fn test_frame_key_new_with_pts() {
        // Arrange
        let frame_key = FrameKey {
            stream: StreamId::A,
            frame_index: 10,
            pts: Some(100),
        };

        // Assert
        assert_eq!(frame_key.stream, StreamId::A);
        assert_eq!(frame_key.frame_index, 10);
        assert_eq!(frame_key.pts, Some(100));
    }

    #[test]
    fn test_frame_key_new_without_pts() {
        // Arrange
        let frame_key = FrameKey {
            stream: StreamId::B,
            frame_index: 20,
            pts: None,
        };

        // Assert
        assert_eq!(frame_key.stream, StreamId::B);
        assert_eq!(frame_key.frame_index, 20);
        assert_eq!(frame_key.pts, None);
    }
}

// ============================================================================
// UnitKey Tests
// ============================================================================

#[cfg(test)]
mod unit_key_tests {
    use super::*;

    #[test]
    fn test_unit_key_new() {
        // Arrange
        let unit_key = UnitKey {
            stream: StreamId::A,
            unit_type: "OBU_FRAME".to_string(),
            offset: 1000,
            size: 500,
        };

        // Assert
        assert_eq!(unit_key.stream, StreamId::A);
        assert_eq!(unit_key.unit_type, "OBU_FRAME");
        assert_eq!(unit_key.offset, 1000);
        assert_eq!(unit_key.size, 500);
    }
}

// ============================================================================
// SpatialBlock Tests
// ============================================================================

#[cfg(test)]
mod spatial_block_tests {
    use super::*;

    #[test]
    fn test_spatial_block_new() {
        // Arrange
        let block = SpatialBlock {
            x: 10,
            y: 20,
            w: 32,
            h: 32,
        };

        // Assert
        assert_eq!(block.x, 10);
        assert_eq!(block.y, 20);
        assert_eq!(block.w, 32);
        assert_eq!(block.h, 32);
    }

    #[test]
    fn test_spatial_block_area() {
        // Arrange
        let block = SpatialBlock {
            x: 0,
            y: 0,
            w: 16,
            h: 16,
        };

        // Act
        let area = block.w * block.h;

        // Assert
        assert_eq!(area, 256);
    }
}

// ============================================================================
// TemporalSelection Tests
// ============================================================================

#[cfg(test)]
mod temporal_selection_tests {
    use super::*;

    #[test]
    fn test_temporal_selection_block_precedence() {
        // Arrange
        let selection = TemporalSelection::Block {
            frame_index: 10,
            block: create_test_block(),
        };

        // Act
        let precedence = selection.precedence();

        // Assert - Block has highest precedence (4)
        assert_eq!(precedence, 4);
    }

    #[test]
    fn test_temporal_selection_point_precedence() {
        // Arrange
        let selection = TemporalSelection::Point { frame_index: 10 };

        // Act
        let precedence = selection.precedence();

        // Assert - Point has precedence 3
        assert_eq!(precedence, 3);
    }

    #[test]
    fn test_temporal_selection_range_precedence() {
        // Arrange
        let selection = TemporalSelection::Range {
            start: 5,
            end: 10,
        };

        // Act
        let precedence = selection.precedence();

        // Assert - Range has precedence 2
        assert_eq!(precedence, 2);
    }

    #[test]
    fn test_temporal_selection_marker_precedence() {
        // Arrange
        let selection = TemporalSelection::Marker { frame_index: 10 };

        // Act
        let precedence = selection.precedence();

        // Assert - Marker has lowest precedence (1)
        assert_eq!(precedence, 1);
    }

    #[test]
    fn test_temporal_selection_precedence_order() {
        // Arrange
        let block = TemporalSelection::Block {
            frame_index: 0,
            block: SpatialBlock { x: 0, y: 0, w: 1, h: 1 },
        };
        let point = TemporalSelection::Point { frame_index: 0 };
        let range = TemporalSelection::Range { start: 0, end: 1 };
        let marker = TemporalSelection::Marker { frame_index: 0 };

        // Act
        let block_prec = block.precedence();
        let point_prec = point.precedence();
        let range_prec = range.precedence();
        let marker_prec = marker.precedence();

        // Assert - Block > Point > Range > Marker
        assert!(block_prec > point_prec);
        assert!(point_prec > range_prec);
        assert!(range_prec > marker_prec);
    }

    #[test]
    fn test_temporal_selection_frame_index_block() {
        // Arrange
        let selection = TemporalSelection::Block {
            frame_index: 42,
            block: create_test_block(),
        };

        // Act
        let frame_index = selection.frame_index();

        // Assert
        assert_eq!(frame_index, 42);
    }

    #[test]
    fn test_temporal_selection_frame_index_point() {
        // Arrange
        let selection = TemporalSelection::Point { frame_index: 99 };

        // Act
        let frame_index = selection.frame_index();

        // Assert
        assert_eq!(frame_index, 99);
    }

    #[test]
    fn test_temporal_selection_frame_index_range() {
        // Arrange
        let selection = TemporalSelection::Range {
            start: 10,
            end: 20,
        };

        // Act
        let frame_index = selection.frame_index();

        // Assert - Returns start of range
        assert_eq!(frame_index, 10);
    }

    #[test]
    fn test_temporal_selection_spatial_block_block() {
        // Arrange
        let block = SpatialBlock {
            x: 5,
            y: 10,
            w: 16,
            h: 16,
        };
        let selection = TemporalSelection::Block {
            frame_index: 0,
            block,
        };

        // Act
        let spatial = selection.spatial_block();

        // Assert
        assert!(spatial.is_some());
        let sb = spatial.unwrap();
        assert_eq!(sb.x, 5);
        assert_eq!(sb.y, 10);
        assert_eq!(sb.w, 16);
        assert_eq!(sb.h, 16);
    }

    #[test]
    fn test_temporal_selection_spatial_block_point() {
        // Arrange
        let selection = TemporalSelection::Point { frame_index: 10 };

        // Act
        let spatial = selection.spatial_block();

        // Assert
        assert!(spatial.is_none());
    }

    #[test]
    fn test_temporal_selection_is_range() {
        // Arrange
        let selection = TemporalSelection::Range {
            start: 0,
            end: 10,
        };

        // Act
        let is_range = selection.is_range();

        // Assert
        assert!(is_range);
    }

    #[test]
    fn test_temporal_selection_is_range_for_block() {
        // Arrange
        let selection = TemporalSelection::Block {
            frame_index: 0,
            block: create_test_block(),
        };

        // Act
        let is_range = selection.is_range();

        // Assert
        assert!(!is_range);
    }

    #[test]
    fn test_temporal_selection_range_bounds() {
        // Arrange
        let selection = TemporalSelection::Range {
            start: 5,
            end: 15,
        };

        // Act
        let bounds = selection.range_bounds();

        // Assert
        assert_eq!(bounds, Some((5, 15)));
    }

    #[test]
    fn test_temporal_selection_range_bounds_for_non_range() {
        // Arrange
        let selection = TemporalSelection::Point { frame_index: 10 };

        // Act
        let bounds = selection.range_bounds();

        // Assert
        assert!(bounds.is_none());
    }
}

// ============================================================================
// DerivedCursor Tests
// ============================================================================

#[cfg(test)]
mod derived_cursor_tests {
    use super::*;

    #[test]
    fn test_derived_cursor_from_selection_point() {
        // Arrange
        let selection = TemporalSelection::Point { frame_index: 25 };

        // Act
        let cursor = DerivedCursor::from_selection(&selection);

        // Assert
        assert_eq!(cursor.frame_index, 25);
        assert!(cursor.spatial_pos.is_none());
    }

    #[test]
    fn test_derived_cursor_from_selection_block() {
        // Arrange
        let selection = TemporalSelection::Block {
            frame_index: 30,
            block: SpatialBlock {
                x: 10,
                y: 20,
                w: 32,
                h: 32,
            },
        };

        // Act
        let cursor = DerivedCursor::from_selection(&selection);

        // Assert
        assert_eq!(cursor.frame_index, 30);
        assert_eq!(cursor.spatial_pos, Some((10, 20)));
    }
}

// ============================================================================
// SelectionState Tests
// ============================================================================

#[cfg(test)]
mod selection_state_tests {
    use super::*;

    #[test]
    fn test_selection_state_default() {
        // Arrange & Act
        let state = SelectionState::default();

        // Assert
        assert_eq!(state.stream_id, StreamId::A);
        assert!(state.temporal.is_none());
        assert!(state.cursor.is_none());
        assert!(state.unit.is_none());
        assert!(state.syntax_node.is_none());
        assert!(state.bit_range.is_none());
        assert!(state.source_view.is_none());
    }

    #[test]
    fn test_selection_state_new_stream_a() {
        // Arrange & Act
        let state = SelectionState::new(StreamId::A);

        // Assert
        assert_eq!(state.stream_id, StreamId::A);
    }

    #[test]
    fn test_selection_state_new_stream_b() {
        // Arrange & Act
        let state = SelectionState::new(StreamId::B);

        // Assert
        assert_eq!(state.stream_id, StreamId::B);
    }

    #[test]
    fn test_selection_state_select_block() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);
        let block = create_test_block();

        // Act
        state.select_block(10, block);

        // Assert
        assert!(state.temporal.is_some());
        match state.temporal {
            Some(TemporalSelection::Block { frame_index, block: b }) => {
                assert_eq!(frame_index, 10);
                assert_eq!(b.x, 10);
                assert_eq!(b.y, 20);
            }
            _ => panic!("Expected Block selection"),
        }
        assert!(state.cursor.is_some());
        assert_eq!(state.cursor.as_ref().unwrap().frame_index, 10);
        assert_eq!(state.cursor.as_ref().unwrap().spatial_pos, Some((10, 20)));
    }

    #[test]
    fn test_selection_state_select_point() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);

        // Act
        state.select_point(15);

        // Assert
        assert!(state.temporal.is_some());
        match state.temporal {
            Some(TemporalSelection::Point { frame_index }) => {
                assert_eq!(frame_index, 15);
            }
            _ => panic!("Expected Point selection"),
        }
        assert!(state.cursor.is_some());
        assert_eq!(state.cursor.as_ref().unwrap().frame_index, 15);
        assert!(state.cursor.as_ref().unwrap().spatial_pos.is_none());
    }

    #[test]
    fn test_selection_state_select_range() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);

        // Act
        state.select_range(5, 10);

        // Assert
        assert!(state.temporal.is_some());
        match state.temporal {
            Some(TemporalSelection::Range { start, end }) => {
                assert_eq!(start, 5);
                assert_eq!(end, 10);
            }
            _ => panic!("Expected Range selection"),
        }
        assert!(state.cursor.is_some());
        assert_eq!(state.cursor.as_ref().unwrap().frame_index, 5);
    }

    #[test]
    fn test_selection_state_select_marker() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);
        // First create a point selection so select_marker will create a Marker
        state.select_point(10);

        // Act
        state.select_marker(20);

        // Assert - When there's an existing Point, select_marker creates a Marker
        assert!(state.temporal.is_some());
        match state.temporal {
            Some(TemporalSelection::Marker { frame_index }) => {
                assert_eq!(frame_index, 20);
            }
            _ => panic!("Expected Marker selection after existing Point"),
        }
    }

    #[test]
    fn test_selection_state_select_marker_on_fresh_state_creates_point() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);

        // Act - select_marker on fresh state creates Point (not Marker)
        state.select_marker(20);

        // Assert - On fresh state, select_marker creates a Point
        assert!(state.temporal.is_some());
        match state.temporal {
            Some(TemporalSelection::Point { frame_index }) => {
                assert_eq!(frame_index, 20);
            }
            _ => panic!("Expected Point selection on fresh state"),
        }
    }

    #[test]
    fn test_selection_state_select_marker_clears_range() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);
        state.select_range(5, 10);

        // Act
        state.select_marker(20);

        // Assert - Should clear range and create point
        match state.temporal {
            Some(TemporalSelection::Point { frame_index }) => {
                assert_eq!(frame_index, 20);
            }
            _ => panic!("Expected Point selection after marker with existing range"),
        }
    }

    #[test]
    fn test_selection_state_clear_temporal() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);
        state.select_point(10);

        // Act
        state.clear_temporal();

        // Assert
        assert!(state.temporal.is_none());
        assert!(state.cursor.is_none());
    }

    #[test]
    fn test_selection_state_select_unit() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);
        let unit_key = create_test_unit_key();

        // Act
        state.select_unit(unit_key.clone());

        // Assert
        assert_eq!(state.unit, Some(unit_key));
        assert!(state.syntax_node.is_none()); // Should clear syntax_node
        assert!(state.bit_range.is_none()); // Should clear bit_range
    }

    #[test]
    fn test_selection_state_select_syntax() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);
        let node_id = create_test_syntax_node_id();
        let bit_range = create_test_bit_range();

        // Act
        state.select_syntax(node_id.clone(), bit_range);

        // Assert
        assert_eq!(state.syntax_node, Some(node_id));
        assert!(state.bit_range.is_some());
    }

    #[test]
    fn test_selection_state_select_bit_range() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);
        let bit_range = create_test_bit_range();

        // Act
        state.select_bit_range(bit_range);

        // Assert
        assert!(state.bit_range.is_some());
    }

    #[test]
    fn test_selection_state_select_spatial_block() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);
        let block = create_test_block();

        // Act
        state.select_spatial_block(10, block);

        // Assert
        assert!(state.temporal.is_some());
        match state.temporal {
            Some(TemporalSelection::Block { frame_index, .. }) => {
                assert_eq!(frame_index, 10);
            }
            _ => panic!("Expected Block selection"),
        }
    }

    #[test]
    fn test_selection_state_current_frame() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);
        state.select_point(25);

        // Act
        let frame = state.current_frame();

        // Assert
        assert_eq!(frame, Some(25));
    }

    #[test]
    fn test_selection_state_current_frame_none() {
        // Arrange
        let state = create_test_selection(StreamId::A);

        // Act
        let frame = state.current_frame();

        // Assert
        assert!(frame.is_none());
    }

    // ========================================================================
    // Resize Handle Tests
    // ========================================================================

    #[test]
    fn test_selection_state_resize_block_bottom() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);
        let block = SpatialBlock {
            x: 10,
            y: 10,
            w: 32,
            h: 32,
        };
        state.select_block(5, block);

        // Act
        state.resize_block_bottom(64);

        // Assert
        match state.temporal {
            Some(TemporalSelection::Block { block: b, .. }) => {
                assert_eq!(b.h, 64);
                assert_eq!(b.y, 10); // y unchanged
            }
            _ => panic!("Expected Block selection"),
        }
    }

    #[test]
    fn test_selection_state_resize_block_top() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);
        let block = SpatialBlock {
            x: 10,
            y: 10,
            w: 32,
            h: 32,
        };
        state.select_block(5, block);

        // Act
        state.resize_block_top(20, 48); // y=20, h=48 maintains bottom at y=42

        // Assert
        match state.temporal {
            Some(TemporalSelection::Block { block: b, .. }) => {
                assert_eq!(b.y, 20);
                assert_eq!(b.h, 48);
            }
            _ => panic!("Expected Block selection"),
        }
    }

    #[test]
    fn test_selection_state_resize_block_left() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);
        let block = SpatialBlock {
            x: 10,
            y: 10,
            w: 32,
            h: 32,
        };
        state.select_block(5, block);

        // Act
        state.resize_block_left(5, 48); // x=5, w=48 maintains right at x=42

        // Assert
        match state.temporal {
            Some(TemporalSelection::Block { block: b, .. }) => {
                assert_eq!(b.x, 5);
                assert_eq!(b.w, 48);
            }
            _ => panic!("Expected Block selection"),
        }
    }

    #[test]
    fn test_selection_state_resize_block_right() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);
        let block = SpatialBlock {
            x: 10,
            y: 10,
            w: 32,
            h: 32,
        };
        state.select_block(5, block);

        // Act
        state.resize_block_right(64);

        // Assert
        match state.temporal {
            Some(TemporalSelection::Block { block: b, .. }) => {
                assert_eq!(b.w, 64);
                assert_eq!(b.x, 10); // x unchanged
            }
            _ => panic!("Expected Block selection"),
        }
    }

    #[test]
    fn test_selection_state_resize_block_top_left() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);
        let block = SpatialBlock {
            x: 10,
            y: 10,
            w: 32,
            h: 32,
        };
        state.select_block(5, block);

        // Act
        state.resize_block_top_left(5, 5, 48, 48);

        // Assert
        match state.temporal {
            Some(TemporalSelection::Block { block: b, .. }) => {
                assert_eq!(b.x, 5);
                assert_eq!(b.y, 5);
                assert_eq!(b.w, 48);
                assert_eq!(b.h, 48);
            }
            _ => panic!("Expected Block selection"),
        }
    }

    #[test]
    fn test_selection_state_resize_block_top_right() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);
        let block = SpatialBlock {
            x: 10,
            y: 10,
            w: 32,
            h: 32,
        };
        state.select_block(5, block);

        // Act
        state.resize_block_top_right(5, 64, 48);

        // Assert
        match state.temporal {
            Some(TemporalSelection::Block { block: b, .. }) => {
                assert_eq!(b.x, 10); // x unchanged
                assert_eq!(b.y, 5);
                assert_eq!(b.w, 64);
                assert_eq!(b.h, 48);
            }
            _ => panic!("Expected Block selection"),
        }
    }

    #[test]
    fn test_selection_state_resize_block_bottom_left() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);
        let block = SpatialBlock {
            x: 10,
            y: 10,
            w: 32,
            h: 32,
        };
        state.select_block(5, block);

        // Act
        state.resize_block_bottom_left(5, 64, 48);

        // Assert
        match state.temporal {
            Some(TemporalSelection::Block { block: b, .. }) => {
                assert_eq!(b.x, 5);
                assert_eq!(b.y, 10); // y unchanged
                assert_eq!(b.w, 64);
                assert_eq!(b.h, 48);
            }
            _ => panic!("Expected Block selection"),
        }
    }

    #[test]
    fn test_selection_state_resize_block_bottom_right() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);
        let block = SpatialBlock {
            x: 10,
            y: 10,
            w: 32,
            h: 32,
        };
        state.select_block(5, block);

        // Act
        state.resize_block_bottom_right(64, 64);

        // Assert
        match state.temporal {
            Some(TemporalSelection::Block { block: b, .. }) => {
                assert_eq!(b.x, 10); // x unchanged
                assert_eq!(b.y, 10); // y unchanged
                assert_eq!(b.w, 64);
                assert_eq!(b.h, 64);
            }
            _ => panic!("Expected Block selection"),
        }
    }

    #[test]
    fn test_selection_state_resize_without_block() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);
        state.select_point(5); // Not a block selection

        // Act - Should not panic
        state.resize_block_bottom(64);

        // Assert - Point selection unchanged
        match state.temporal {
            Some(TemporalSelection::Point { frame_index }) => {
                assert_eq!(frame_index, 5);
            }
            _ => panic!("Expected Point selection"),
        }
    }
}

// ============================================================================
// SelectionAction Tests
// ============================================================================

#[cfg(test)]
mod selection_action_tests {
    use super::*;

    #[test]
    fn test_selection_action_select_block() {
        // Arrange
        let action = SelectionAction::SelectBlock {
            frame_index: 10,
            block: create_test_block(),
        };

        // Act
        let mut state = create_test_selection(StreamId::A);
        SelectionReducer::reduce_mut(&mut state, action);

        // Assert
        assert!(state.temporal.is_some());
    }

    #[test]
    fn test_selection_action_select_point() {
        // Arrange
        let action = SelectionAction::SelectPoint { frame_index: 15 };

        // Act
        let mut state = create_test_selection(StreamId::A);
        SelectionReducer::reduce_mut(&mut state, action);

        // Assert
        assert!(state.temporal.is_some());
    }

    #[test]
    fn test_selection_action_select_range() {
        // Arrange
        let action = SelectionAction::SelectRange {
            start: 5,
            end: 10,
        };

        // Act
        let mut state = create_test_selection(StreamId::A);
        SelectionReducer::reduce_mut(&mut state, action);

        // Assert
        assert!(state.temporal.is_some());
    }

    #[test]
    fn test_selection_action_clear_temporal() {
        // Arrange
        let action = SelectionAction::ClearTemporal;
        let mut state = create_test_selection(StreamId::A);
        state.select_point(10);

        // Act
        SelectionReducer::reduce_mut(&mut state, action);

        // Assert
        assert!(state.temporal.is_none());
    }

    #[test]
    fn test_selection_action_select_unit() {
        // Arrange
        let unit_key = create_test_unit_key();
        let action = SelectionAction::SelectUnit {
            unit: unit_key.clone(),
        };

        // Act
        let mut state = create_test_selection(StreamId::A);
        SelectionReducer::reduce_mut(&mut state, action);

        // Assert
        assert_eq!(state.unit, Some(unit_key));
    }

    #[test]
    fn test_selection_action_select_syntax() {
        // Arrange
        let node_id = create_test_syntax_node_id();
        let bit_range = create_test_bit_range();
        let action = SelectionAction::SelectSyntax {
            node_id: node_id.clone(),
            bit_range,
        };

        // Act
        let mut state = create_test_selection(StreamId::A);
        SelectionReducer::reduce_mut(&mut state, action);

        // Assert
        assert_eq!(state.syntax_node, Some(node_id));
    }

    #[test]
    fn test_selection_action_select_bit_range() {
        // Arrange
        let bit_range = create_test_bit_range();
        let action = SelectionAction::SelectBitRange { bit_range };

        // Act
        let mut state = create_test_selection(StreamId::A);
        SelectionReducer::reduce_mut(&mut state, action);

        // Assert
        assert!(state.bit_range.is_some());
    }

    #[test]
    fn test_selection_action_clear_all() {
        // Arrange
        let action = SelectionAction::ClearAll;
        let mut state = create_test_selection(StreamId::B);
        state.select_point(10);
        state.select_unit(create_test_unit_key());

        // Act
        SelectionReducer::reduce_mut(&mut state, action);

        // Assert
        assert!(state.temporal.is_none());
        assert!(state.unit.is_none());
        assert_eq!(state.stream_id, StreamId::B); // Stream ID preserved
    }
}

// ============================================================================
// SelectionReducer Tests
// ============================================================================

#[cfg(test)]
mod selection_reducer_tests {
    use super::*;

    #[test]
    fn test_selection_reducer_reduce_returns_new_state() {
        // Arrange
        let state = create_test_selection(StreamId::A);
        let action = SelectionAction::SelectPoint { frame_index: 20 };

        // Act
        let new_state = SelectionReducer::reduce(state, action);

        // Assert
        assert!(new_state.temporal.is_some());
    }

    #[test]
    fn test_selection_reducer_reduce_mut_updates_in_place() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);
        let action = SelectionAction::SelectPoint { frame_index: 30 };

        // Act
        SelectionReducer::reduce_mut(&mut state, action);

        // Assert
        assert!(state.temporal.is_some());
    }

    #[test]
    fn test_selection_reducer_preserves_stream_id() {
        // Arrange
        let state = SelectionState::new(StreamId::B);
        let action = SelectionAction::ClearAll;

        // Act
        let new_state = SelectionReducer::reduce(state, action);

        // Assert
        assert_eq!(new_state.stream_id, StreamId::B);
    }

    #[test]
    fn test_selection_reducer_unit_clears_syntax() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);
        state.select_syntax(create_test_syntax_node_id(), create_test_bit_range());

        // Act - Select unit should clear syntax
        let action = SelectionAction::SelectUnit {
            unit: create_test_unit_key(),
        };
        SelectionReducer::reduce_mut(&mut state, action);

        // Assert
        assert!(state.unit.is_some());
        assert!(state.syntax_node.is_none()); // Cleared
        assert!(state.bit_range.is_none()); // Cleared
    }
}

// ============================================================================
// Edge Cases
// ============================================================================

#[cfg(test)]
mod edge_case_tests {
    use super::*;

    #[test]
    fn test_selection_zero_frame_index() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);

        // Act
        state.select_point(0);

        // Assert
        assert_eq!(state.current_frame(), Some(0));
    }

    #[test]
    fn test_selection_large_frame_index() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);
        let large_index = usize::MAX - 1000;

        // Act
        state.select_point(large_index);

        // Assert
        assert_eq!(state.current_frame(), Some(large_index));
    }

    #[test]
    fn test_range_with_zero_length() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);

        // Act
        state.select_range(10, 10);

        // Assert
        match state.temporal {
            Some(TemporalSelection::Range { start, end }) => {
                assert_eq!(start, 10);
                assert_eq!(end, 10);
            }
            _ => panic!("Expected Range selection"),
        }
    }

    #[test]
    fn test_multiple_selections_last_wins() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);

        // Act
        state.select_point(10);
        state.select_point(20);
        state.select_point(30);

        // Assert
        assert_eq!(state.current_frame(), Some(30));
    }

    #[test]
    fn test_block_then_point_clears_block() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);
        state.select_block(10, create_test_block());

        // Act - Point selection should replace block
        state.select_point(20);

        // Assert
        match state.temporal {
            Some(TemporalSelection::Point { frame_index }) => {
                assert_eq!(frame_index, 20);
            }
            _ => panic!("Expected Point selection"),
        }
    }

    #[test]
    fn test_range_then_marker_clears_range() {
        // Arrange
        let mut state = create_test_selection(StreamId::A);
        state.select_range(5, 10);

        // Act - Marker should clear range and create point
        state.select_marker(15);

        // Assert
        match state.temporal {
            Some(TemporalSelection::Point { frame_index }) => {
                assert_eq!(frame_index, 15);
            }
            _ => panic!("Expected Point selection"),
        }
    }
}

// ============================================================================
// Audit U02 (#776): resize handles, reducer equivalence, invariants
// ============================================================================

#[cfg(test)]
mod audit_resize_tests {
    use super::*;

    const START: SpatialBlock = SpatialBlock { x: 10, y: 20, w: 30, h: 40 };

    /// Every resize handle with the block it must produce from `START` (distinct argument
    /// values, so a field taken from the wrong argument shows).
    #[allow(clippy::type_complexity)]
    fn handles() -> Vec<(&'static str, fn(&mut SelectionState), SpatialBlock)> {
        vec![
            ("bottom", |s| s.resize_block_bottom(4), SpatialBlock { h: 4, ..START }),
            ("top", |s| s.resize_block_top(1, 4), SpatialBlock { y: 1, h: 4, ..START }),
            ("left", |s| s.resize_block_left(1, 3), SpatialBlock { x: 1, w: 3, ..START }),
            ("right", |s| s.resize_block_right(3), SpatialBlock { w: 3, ..START }),
            (
                "top_left",
                |s| s.resize_block_top_left(1, 2, 3, 4),
                SpatialBlock { x: 1, y: 2, w: 3, h: 4 },
            ),
            (
                "top_right",
                |s| s.resize_block_top_right(2, 3, 4),
                SpatialBlock { y: 2, w: 3, h: 4, ..START },
            ),
            (
                "bottom_left",
                |s| s.resize_block_bottom_left(1, 3, 4),
                SpatialBlock { x: 1, w: 3, h: 4, ..START },
            ),
            (
                "bottom_right",
                |s| s.resize_block_bottom_right(3, 4),
                SpatialBlock { w: 3, h: 4, ..START },
            ),
        ]
    }

    #[test]
    fn every_handle_moves_only_its_edges_and_refreshes_the_cursor() {
        for (name, resize, expected) in handles() {
            let mut state = create_test_selection(StreamId::B);
            state.select_block(7, START);
            resize(&mut state);
            assert_eq!(
                state.temporal,
                Some(TemporalSelection::Block { frame_index: 7, block: expected }),
                "{name}"
            );
            assert_eq!(
                state.cursor,
                Some(DerivedCursor { frame_index: 7, spatial_pos: Some((expected.x, expected.y)) }),
                "{name}: cursor follows the moved corner"
            );
        }
    }

    #[test]
    fn every_handle_is_a_no_op_without_a_block_selection() {
        let non_block: [fn(&mut SelectionState); 4] = [
            |_| {},
            |s| s.select_point(3),
            |s| s.select_range(2, 9),
            |s| {
                s.select_point(1);
                s.select_marker(5);
            },
        ];
        for (name, resize, _) in handles() {
            for setup in non_block {
                let mut state = create_test_selection(StreamId::A);
                setup(&mut state);
                let before = (state.temporal.clone(), state.cursor);
                resize(&mut state);
                assert_eq!((state.temporal.clone(), state.cursor), before, "{name}");
            }
        }
    }

    #[test]
    fn zero_and_max_sizes_are_stored_as_given() {
        let mut state = create_test_selection(StreamId::A);
        state.select_block(0, START);
        state.resize_block_bottom_right(0, u32::MAX);
        assert_eq!(
            state.temporal.as_ref().and_then(TemporalSelection::spatial_block),
            Some(SpatialBlock { w: 0, h: u32::MAX, ..START })
        );
    }
}

#[cfg(test)]
mod audit_selection_edge_tests {
    use super::*;

    #[test]
    fn a_reversed_range_is_stored_unvalidated() {
        let mut state = create_test_selection(StreamId::A);
        state.select_range(9, 2);
        assert_eq!(state.temporal.as_ref().and_then(TemporalSelection::range_bounds), Some((9, 2)));
        assert_eq!(state.current_frame(), Some(9));
    }

    #[test]
    fn usize_max_frame_indices_round_trip() {
        let mut state = create_test_selection(StreamId::A);
        state.select_point(usize::MAX);
        assert_eq!(state.current_frame(), Some(usize::MAX));
        state.select_marker(usize::MAX - 1);
        assert_eq!(state.temporal, Some(TemporalSelection::Marker { frame_index: usize::MAX - 1 }));
    }

    #[test]
    fn a_marker_over_a_block_or_marker_stays_a_marker() {
        for setup in [
            (|s: &mut SelectionState| s.select_block(1, create_test_block())) as fn(&mut SelectionState),
            |s| {
                s.select_point(1);
                s.select_marker(2);
            },
        ] {
            let mut state = create_test_selection(StreamId::A);
            setup(&mut state);
            state.select_marker(8);
            assert_eq!(state.temporal, Some(TemporalSelection::Marker { frame_index: 8 }));
            assert_eq!(state.cursor, Some(DerivedCursor { frame_index: 8, spatial_pos: None }));
        }
    }

    #[test]
    fn select_bit_range_leaves_syntax_node_and_unit_alone() {
        // The hex->syntax lookup lives in Core (see core_test's #1051 case).
        let mut state = create_test_selection(StreamId::A);
        state.select_unit(create_test_unit_key());
        state.select_syntax(create_test_syntax_node_id(), BitRange::new(0, 4));
        state.select_bit_range(BitRange::new(8, 16));
        assert_eq!(state.bit_range, Some(BitRange::new(8, 16)));
        assert_eq!(state.syntax_node, Some(create_test_syntax_node_id()));
        assert!(state.unit.is_some());
    }

    #[test]
    fn select_syntax_keeps_the_unit_and_select_unit_clears_syntax_and_bits() {
        let mut state = create_test_selection(StreamId::A);
        state.select_unit(create_test_unit_key());
        state.select_syntax(create_test_syntax_node_id(), BitRange::new(0, 4));
        assert!(state.unit.is_some());
        state.select_unit(create_test_unit_key());
        assert!(state.syntax_node.is_none() && state.bit_range.is_none());
    }

    #[test]
    fn clear_all_keeps_the_stream_and_drops_everything_else() {
        let mut state = create_test_selection(StreamId::B);
        state.select_block(3, create_test_block());
        state.select_unit(create_test_unit_key());
        state.select_syntax(create_test_syntax_node_id(), create_test_bit_range());
        state.source_view = Some("Hex".to_string());
        let cleared = SelectionReducer::reduce(state, SelectionAction::ClearAll);
        assert_eq!(cleared.stream_id, StreamId::B);
        assert!(cleared.temporal.is_none() && cleared.cursor.is_none());
        assert!(cleared.unit.is_none() && cleared.syntax_node.is_none());
        assert!(cleared.bit_range.is_none() && cleared.source_view.is_none());
    }
}

#[cfg(test)]
mod audit_reducer_property_tests {
    //! The reducer against the direct `SelectionState` methods (differential), plus the
    //! "cursor is derived from temporal" invariant over random action sequences.
    use super::*;
    use proptest::prelude::*;

    fn block() -> impl Strategy<Value = SpatialBlock> {
        (any::<u32>(), any::<u32>(), any::<u32>(), any::<u32>())
            .prop_map(|(x, y, w, h)| SpatialBlock { x, y, w, h })
    }

    fn action() -> impl Strategy<Value = SelectionAction> {
        prop_oneof![
            (0usize..50, block()).prop_map(|(frame_index, block)| SelectionAction::SelectBlock { frame_index, block }),
            (0usize..50).prop_map(|frame_index| SelectionAction::SelectPoint { frame_index }),
            (0usize..50, 0usize..50).prop_map(|(start, end)| SelectionAction::SelectRange { start, end }),
            (0usize..50).prop_map(|frame_index| SelectionAction::SelectMarker { frame_index }),
            Just(SelectionAction::ClearTemporal),
            (0u64..1000, 0usize..64).prop_map(|(offset, size)| SelectionAction::SelectUnit {
                unit: UnitKey { stream: StreamId::A, unit_type: "OBU".into(), offset, size }
            }),
            (0u64..1000, 1u64..64).prop_map(|(s, n)| SelectionAction::SelectSyntax {
                node_id: format!("n{s}"),
                bit_range: BitRange::new(s, s + n),
            }),
            (0u64..1000, 1u64..64).prop_map(|(s, n)| SelectionAction::SelectBitRange { bit_range: BitRange::new(s, s + n) }),
            Just(SelectionAction::ClearAll),
        ]
    }

    /// The same action applied through the `SelectionState` methods.
    fn apply_direct(state: &mut SelectionState, action: SelectionAction) {
        match action {
            SelectionAction::SelectBlock { frame_index, block } => state.select_block(frame_index, block),
            SelectionAction::SelectPoint { frame_index } => state.select_point(frame_index),
            SelectionAction::SelectRange { start, end } => state.select_range(start, end),
            SelectionAction::SelectMarker { frame_index } => state.select_marker(frame_index),
            SelectionAction::ClearTemporal => state.clear_temporal(),
            SelectionAction::SelectUnit { unit } => state.select_unit(unit),
            SelectionAction::SelectSyntax { node_id, bit_range } => state.select_syntax(node_id, bit_range),
            SelectionAction::SelectBitRange { bit_range } => state.select_bit_range(bit_range),
            SelectionAction::ClearAll => *state = SelectionState::new(state.stream_id),
        }
    }

    fn snapshot(s: &SelectionState) -> String {
        serde_json::to_string(s).unwrap()
    }

    proptest! {
        #[test]
        fn reduce_reduce_mut_and_direct_calls_agree(
            stream in prop_oneof![Just(StreamId::A), Just(StreamId::B)],
            actions in prop::collection::vec(action(), 0..40),
        ) {
            let mut pure = SelectionState::new(stream);
            let mut in_place = SelectionState::new(stream);
            let mut direct = SelectionState::new(stream);
            for a in actions {
                pure = SelectionReducer::reduce(pure, a.clone());
                SelectionReducer::reduce_mut(&mut in_place, a.clone());
                apply_direct(&mut direct, a);
                prop_assert_eq!(snapshot(&pure), snapshot(&direct));
                prop_assert_eq!(snapshot(&in_place), snapshot(&direct));
                // Invariant: the cursor is always derived from the temporal selection.
                prop_assert_eq!(pure.cursor, pure.temporal.as_ref().map(DerivedCursor::from_selection));
                prop_assert_eq!(pure.current_frame(), pure.temporal.as_ref().map(TemporalSelection::frame_index));
                prop_assert_eq!(pure.stream_id, stream);
            }
        }

        #[test]
        fn temporal_actions_never_touch_structural_fields(
            actions in prop::collection::vec(action(), 0..30),
        ) {
            let mut state = SelectionState::new(StreamId::A);
            state.select_unit(create_test_unit_key());
            state.select_syntax(create_test_syntax_node_id(), create_test_bit_range());
            let structural = (state.unit.clone(), state.syntax_node.clone(), state.bit_range);
            for a in actions.into_iter().filter(|a| matches!(
                a,
                SelectionAction::SelectBlock { .. } | SelectionAction::SelectPoint { .. }
                    | SelectionAction::SelectRange { .. } | SelectionAction::SelectMarker { .. }
                    | SelectionAction::ClearTemporal
            )) {
                state = SelectionReducer::reduce(state, a);
            }
            prop_assert_eq!((state.unit.clone(), state.syntax_node.clone(), state.bit_range), structural);
        }

        #[test]
        fn precedence_orders_the_four_kinds(frame in any::<usize>(), b in block()) {
            let kinds = [
                TemporalSelection::Block { frame_index: frame, block: b },
                TemporalSelection::Point { frame_index: frame },
                TemporalSelection::Range { start: frame, end: frame },
                TemporalSelection::Marker { frame_index: frame },
            ];
            let prec: Vec<u8> = kinds.iter().map(TemporalSelection::precedence).collect();
            prop_assert_eq!(prec, vec![4, 3, 2, 1]);
            for k in &kinds {
                prop_assert_eq!(k.frame_index(), frame);
                prop_assert_eq!(k.spatial_block().is_some(), matches!(k, TemporalSelection::Block { .. }));
                prop_assert_eq!(k.is_range(), k.range_bounds().is_some());
            }
        }
    }
}
