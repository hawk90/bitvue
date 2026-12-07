/**
 * B-Pyramid Timeline Component
 *
 * Renders the timeline visualization with temporal level rows
 * Includes reference arrows for the current frame
 */

import {
  ForwardedRef,
  forwardRef,
  useRef,
  useEffect,
  useCallback,
} from "react";
import type { FrameInfo } from "../../../types/video";
import {
  TemporalLevel,
  FrameWithLevel,
  TemporalAnalysis,
} from "./BPyramidTypes";
import {
  usePreRenderedArrows,
  ArrowPosition,
  PathCalculator,
  FrameInfoBase,
} from "../../usePreRenderedArrows";
import { getFrameTypeColor, isKeyframe } from "../../../types/video";
import { type ArrowLanes, laneOffset } from "../../arrowLanes";

const CIRCLE_RADIUS = 6; // 12px diameter circles

// Lanes are measured from the circle's bottom edge (where `usePreRenderedArrows` measures a label's
// y from), and each path below draws its horizontal segment on them, so a label sits on its own
// line (#697: the labels used the thumbnail filmstrip's 30/12 and fell 36px+ below their lines,
// outside the panel).
// Default view: lane 0 runs through the circle centers, one lane per 10px below that.
const STRAIGHT_LANES: ArrowLanes = {
  baseOffset: -CIRCLE_RADIUS,
  spacingPerSlot: 10,
};
// "Show All Refs": below the row, down -> across -> up.
const BELOW_LANES: ArrowLanes = { baseOffset: 16, spacingPerSlot: 8 };

/**
 * Analyze all frames and derive a real GOP-hierarchy level per frame from the reference graph:
 * a frame's level is 1 + the deepest level among any of its `ref_frames` that it depends on
 * *backward* in display order (i.e. a not-yet-displayed frame -- the actual definition of
 * hierarchical/B-like prediction), computed via a single forward pass since AV1 references only
 * ever point to already-decoded (lower frame_index) frames. Frames with no such backward
 * reference -- keyframes and ordinary forward-only P-frames -- are level 0. This replaces the
 * old `temporal_id`-only leveling: `temporal_id` is AV1's SVC scalability field, which ordinary
 * (non-SVC) encodes never set above 0, so it produced a flat "pyramid" for essentially all real
 * content. `temporal_id` is kept as a last-resort fallback only when a frame's level comes out 0
 * via the ref-graph method *and* temporal_id is itself a defined value > 0 (a stream with real
 * temporal layering but no usable display_order data) -- untested against any local fixture.
 */
export function analyzeTemporalLevels(frames: FrameInfo[]): TemporalAnalysis {
  if (frames.length === 0) {
    return {
      levels: [],
      gopBoundaries: [],
      frameMap: new Map(),
      framePositions: new Map(),
    };
  }

  // Find all keyframes to identify GOP boundaries
  const keyframes = [
    0,
    ...frames
      .filter((f, i) => i > 0 && isKeyframe(f.frame_type, f.key_frame))
      .map((f) => f.frame_index),
  ];

  const displayOrderByIndex = new Map<number, number>();
  for (const f of frames) {
    if (f.display_order !== undefined) {
      displayOrderByIndex.set(f.frame_index, f.display_order);
    }
  }

  const frameMap = new Map<number, FrameWithLevel>();
  const levelMap = new Map<number, FrameWithLevel[]>();
  const levelByIndex = new Map<number, number>();

  frames.forEach((frame) => {
    const isKey = isKeyframe(frame.frame_type, frame.key_frame);
    const refFrames = frame.ref_frames || [];
    const ownDisplayOrder = displayOrderByIndex.get(frame.frame_index);

    const backwardRefs =
      ownDisplayOrder === undefined
        ? []
        : refFrames.filter((refIdx) => {
            const refDisplayOrder = displayOrderByIndex.get(refIdx);
            return (
              refDisplayOrder !== undefined && refDisplayOrder > ownDisplayOrder
            );
          });
    const hasBackwardRef = backwardRefs.length > 0;

    // A hierarchically-referenced frame's depth is bounded by *all* its references' depths, not
    // just the backward one(s) -- e.g. a frame can forward-reference an already-deep frame (one
    // nested several levels in from an earlier bisection) while its only backward ref is a
    // shallow anchor; the frame is still exactly as deep as its deepest dependency either way.
    // `hasBackwardRef` (computed above from backwardRefs alone) is what decides *whether* this is
    // a nested frame at all -- a purely forward-referencing frame stays level 0 regardless of
    // what its references' own levels are.
    let level = hasBackwardRef
      ? 1 +
        Math.max(...refFrames.map((refIdx) => levelByIndex.get(refIdx) ?? 0))
      : 0;

    if (
      level === 0 &&
      frame.temporal_id !== undefined &&
      frame.temporal_id > 0
    ) {
      level = frame.temporal_id;
    }

    levelByIndex.set(frame.frame_index, level);

    const frameWithLevel: FrameWithLevel = {
      index: frame.frame_index,
      frameIndex: frame.frame_index,
      frameType: frame.frame_type,
      refFrames,
      level,
      isKeyframe: isKey,
      hasBackwardRef,
    };

    frameMap.set(frame.frame_index, frameWithLevel);

    if (!levelMap.has(level)) {
      levelMap.set(level, []);
    }
    levelMap.get(level)!.push(frameWithLevel);
  });

  // Convert to sorted levels (highest first for top-down display)
  const maxLevel = Math.max(...levelMap.keys());
  const levels: TemporalLevel[] = [];

  for (let l = maxLevel; l >= 0; l--) {
    if (levelMap.has(l)) {
      levels.push({
        level: l,
        frames: levelMap.get(l)!.sort((a, b) => a.frameIndex - b.frameIndex),
      });
    }
  }

  return {
    levels,
    gopBoundaries: keyframes,
    frameMap,
    framePositions: new Map(), // Will be populated by DOM measurements
  };
}

interface BPyramidTimelineProps {
  frames: FrameInfo[];
  currentFrameIndex: number;
  onFrameClick: (frameIndex: number) => void;
  getFrameTypeColorClass: (frameType: string) => string;
  levels: TemporalLevel[];
  frameMap: Map<number, FrameWithLevel>;
  gopBoundaries: number[];
  /** See BPyramidViewProps.showAllArrows -- shows every frame's arrows at once (dimmed for
   * non-selected sources) instead of gating to only the currently-selected frame. */
  showAllArrows?: boolean;
}

export const BPyramidTimeline = forwardRef<
  HTMLDivElement,
  BPyramidTimelineProps
>(
  (
    {
      frames,
      currentFrameIndex,
      onFrameClick,
      getFrameTypeColorClass,
      levels,
      frameMap,
      gopBoundaries,
      showAllArrows = false,
    }: BPyramidTimelineProps,
    forwardedRef: ForwardedRef<HTMLDivElement>,
  ) => {
    const circleSize = 12; // 12px diameter circles
    const cellGap = 8;
    const totalCellWidth = circleSize + cellGap;

    const svgRef = useRef<SVGSVGElement>(null);
    const containerRef = useRef<HTMLDivElement>(null);
    // The arrow SVG is positioned in `.bpyramid-levels`, not in the scrolling container (#702).
    const levelsRef = useRef<HTMLDivElement>(null);

    // Path calculator for arrows from circle edges (left-to-left or right-to-right)
    const calculateStraightPath: PathCalculator = useCallback(
      (
        sourcePos: ArrowPosition,
        targetPos: ArrowPosition,
        _sourceFrame: FrameInfoBase,
        _targetFrame: FrameInfoBase,
        slotIndex: number,
      ) => {
        const circleRadius = CIRCLE_RADIUS;
        const verticalOffset = laneOffset(STRAIGHT_LANES, slotIndex);

        // Determine direction based on horizontal position
        const goRight = targetPos.centerX > sourcePos.centerX;

        // Start from left or right edge of source circle, with vertical offset
        const startX = goRight
          ? sourcePos.centerX + circleRadius
          : sourcePos.centerX - circleRadius;
        const startY = (sourcePos.bottom ?? sourcePos.top) + verticalOffset;

        // End at left or right edge of target circle, with vertical offset
        const endX = goRight
          ? targetPos.centerX - circleRadius
          : targetPos.centerX + circleRadius;
        const endY = (targetPos.bottom ?? targetPos.top) + verticalOffset;

        // Arrow path: horizontal line from source to target
        return `M ${startX} ${startY} L ${endX} ${endY}`;
      },
      [],
    );

    // Path calculator for showAllArrows ("Show All Refs" toggle): routes below the frame row instead of
    // straight through circle centers. calculateStraightPath's near-zero vertical offset is fine
    // when only one frame's 1-2 arrows are visible at a time (the original B-Pyramid behavior),
    // but with every frame's arrows shown at once, most single-ref frames all land on slotIndex 0
    // -- i.e. the same near-zero offset -- and the resulting pile of overlapping horizontal lines
    // draws straight through the frame circles themselves rather than around them. Dropping below
    // the row (down -> across -> up, matching ThumbnailsView/VirtualizedThumbnailsView's shape)
    // keeps arrows visually clear of frame boundaries regardless of how many stack up.
    const calculateBelowPath: PathCalculator = useCallback(
      (
        sourcePos: ArrowPosition,
        targetPos: ArrowPosition,
        sourceFrame: FrameInfoBase,
        targetFrame: FrameInfoBase,
        slotIndex: number,
      ) => {
        // `slotIndex` is already scoped per direction (usePreRenderedArrows tracks
        // backward/forward refs as separate stacks), so refs on both sides don't pile into one
        // tower.
        const verticalOffset = laneOffset(BELOW_LANES, slotIndex);
        // Fan the takeoff point instead of every stacked line dropping from the exact same pixel
        // (must match usePreRenderedArrows' identical `sourceX` formula, which positions this
        // slot's label on the same point) -- leans each line toward the side it's about to turn.
        const isForward = targetFrame.frame_index > sourceFrame.frame_index;
        const fanSpacing = 6;
        const fannedSourceX =
          sourcePos.centerX + (isForward ? -1 : 1) * slotIndex * fanSpacing;
        const sourceBottom = sourcePos.bottom ?? sourcePos.top;
        const targetBottom = targetPos.bottom ?? targetPos.top;
        return `M ${fannedSourceX} ${sourceBottom} L ${fannedSourceX} ${sourceBottom + verticalOffset} L ${targetPos.centerX} ${targetBottom + verticalOffset} L ${targetPos.centerX} ${targetBottom}`;
      },
      [],
    );

    // Use shared hook for pre-rendered arrows
    const { allArrowData, svgWidth } = usePreRenderedArrows({
      containerRef,
      originRef: levelsRef,
      frames,
      getFrameTypeColor,
      calculatePath: showAllArrows ? calculateBelowPath : calculateStraightPath,
      lanes: showAllArrows ? BELOW_LANES : STRAIGHT_LANES,
      // The hook computes once and only recomputes when this key changes: without it, toggling
      // "Show All Refs" kept the previous mode's paths and label lanes (#697).
      recalcKey: showAllArrows ? "below" : "straight",
      enabled: true,
    });

    // Sync forwardedRef with containerRef
    useEffect(() => {
      if (typeof forwardedRef === "function") {
        forwardedRef(containerRef.current);
      } else if (forwardedRef) {
        forwardedRef.current = containerRef.current;
      }
    }, [forwardedRef]);

    return (
      <div className="bpyramid-timeline-container" ref={containerRef}>
        <div
          ref={levelsRef}
          className={`bpyramid-levels ${showAllArrows ? "bpyramid-levels--with-graph" : ""}`}
          style={{ position: "relative" }}
        >
          {levels.map((levelData) => (
            <div key={levelData.level} className="bpyramid-level-row">
              <div className="bpyramid-level-label">L{levelData.level}</div>
              <div
                className="bpyramid-timeline-track"
                style={{
                  display: "grid",
                  gridTemplateColumns: `repeat(${frames.length}, ${totalCellWidth}px)`,
                  gap: `${cellGap}px`,
                }}
              >
                {frames.map((frame) => {
                  const frameWithLevel = frameMap.get(frame.frame_index);
                  const belongsToLevel =
                    frameWithLevel?.level === levelData.level;

                  if (!belongsToLevel) {
                    return (
                      <div
                        key={frame.frame_index}
                        className="bpyramid-cell-empty"
                      />
                    );
                  }

                  const isSelected = frame.frame_index === currentFrameIndex;
                  const isGopBoundary = gopBoundaries.includes(
                    frame.frame_index,
                  );
                  // AV1's real frame_type is never "B" (spec has no B frame_type at all) -- a
                  // frame that actually depends on a not-yet-displayed reference is still
                  // hierarchically B-like, so this view colors it as B while keeping the raw
                  // wire type visible in the tooltip rather than overwriting it.
                  const displayType = frameWithLevel.hasBackwardRef
                    ? "B"
                    : frame.frame_type;

                  return (
                    <div
                      key={frame.frame_index}
                      data-frame-index={frame.frame_index}
                      className={`bpyramid-frame-circle ${getFrameTypeColorClass(displayType)} ${
                        isSelected ? "selected" : ""
                      } ${isGopBoundary ? "gop-boundary" : ""}`}
                      onClick={() => onFrameClick(frame.frame_index)}
                      style={{
                        width: `${circleSize}px`,
                        height: `${circleSize}px`,
                        backgroundColor: getFrameTypeColor(displayType),
                      }}
                      title={
                        frameWithLevel.hasBackwardRef
                          ? `Frame ${frame.frame_index}: ${frame.frame_type} (hierarchical B, Level ${levelData.level})`
                          : `Frame ${frame.frame_index}: ${frame.frame_type} (Level ${levelData.level})`
                      }
                    />
                  );
                })}
              </div>
            </div>
          ))}

          {/* Reference arrows SVG overlay */}
          {allArrowData.length > 0 && svgWidth > 0 && (
            <svg
              ref={svgRef}
              className="bpyramid-arrows-overlay"
              xmlns="http://www.w3.org/2000/svg"
              style={{
                position: "absolute",
                top: 0,
                left: 0,
                width: `${svgWidth}px`,
                height: "100%",
                pointerEvents: "none",
                zIndex: 10,
              }}
            >
              <defs>
                <marker
                  id="bpyramid-arrowhead"
                  markerWidth="6"
                  markerHeight="6"
                  refX="5"
                  refY="3"
                  orient="auto"
                >
                  <path d="M 0 0 L 6 3 L 0 6 z" fill="currentColor" />
                </marker>
              </defs>
              {allArrowData.map((arrow) => {
                const isSelectedSource =
                  arrow.sourceFrameIndex === currentFrameIndex;
                const isVisible = showAllArrows || isSelectedSource;
                const opacity = !isVisible
                  ? 0
                  : showAllArrows && !isSelectedSource
                    ? 0.25
                    : 0.7;
                // With every frame's arrows shown at once (showAllArrows), rendering every
                // dimmed arrow's slot label too just tiles hundreds of overlapping "REF0"/"REF1"
                // strings into solid noise bands with no per-frame info at that density -- keep
                // labels only for the frame the user actually selected.
                const showLabel =
                  isVisible && (!showAllArrows || isSelectedSource);

                return (
                  <g
                    key={`${arrow.sourceFrameIndex}-${arrow.targetFrameIndex}-${arrow.slotIndex}`}
                  >
                    <path
                      d={arrow.pathData}
                      fill="none"
                      stroke={arrow.color}
                      strokeWidth="1.5"
                      strokeOpacity={opacity}
                      visibility={isVisible ? "visible" : "hidden"}
                      markerEnd="url(#bpyramid-arrowhead)"
                    />
                    {/* Slot label at the start of the arrow */}
                    <text
                      x={arrow.labelX ?? arrow.sourceX}
                      y={arrow.labelY}
                      fill={arrow.color}
                      fontSize="7"
                      fontFamily="monospace"
                      fontWeight="600"
                      opacity={opacity}
                      visibility={showLabel ? "visible" : "hidden"}
                      textAnchor="middle"
                      dominantBaseline="middle"
                    >
                      {arrow.label}
                    </text>
                  </g>
                );
              })}
            </svg>
          )}
        </div>
      </div>
    );
  },
);

BPyramidTimeline.displayName = "BPyramidTimeline";
