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
} from "../../usePreRenderedArrows";
import { getFrameTypeColor, isKeyframe } from "../../../types/video";
import { type ArrowLanes } from "../../arrowLanes";

const CIRCLE_RADIUS = 6; // 12px diameter circles

// Reference lines run straight from circle to circle, as in the AV1 spec's temporal-layer figures
// (7.x scalability metadata, L1T2/L1T3) and the reference analyzer's Hierarchy view: the levels put
// the circles on different rows, so a straight line already shows the hierarchy. No per-line
// labels -- the reference name is in each line's tooltip (#704: lane-0 labels sat on the circle
// row, under the circles in between). The hook still places labels on lanes; this view ignores them.
const NO_LANES: ArrowLanes = { baseOffset: 0, spacingPerSlot: 0 };
// Same-row references (e.g. P -> earlier P on level 0) would be collinear with each other and with
// every circle between them: bow them above the row instead, higher for farther targets so two
// such lines never coincide.
const SAME_ROW_BOW_MIN = 8;
const SAME_ROW_BOW_PER_PX = 0.08;
const SAME_ROW_BOW_MAX = 24;

/** Line from the edge of the source circle to the edge of the target circle (centers given). */
export function bpyramidRefPath(
  sx: number,
  sy: number,
  tx: number,
  ty: number,
): string {
  const dx = tx - sx;
  const dy = ty - sy;
  if (Math.abs(dy) < 1) {
    // Same row: quadratic arc over the row, leaving and entering through the circles' tops.
    const bow = Math.min(
      SAME_ROW_BOW_MAX,
      SAME_ROW_BOW_MIN + Math.abs(dx) * SAME_ROW_BOW_PER_PX,
    );
    const midX = (sx + tx) / 2;
    // A quadratic's peak is half its control point's offset.
    return `M ${sx} ${sy - CIRCLE_RADIUS} Q ${midX} ${sy - 2 * bow} ${tx} ${ty - CIRCLE_RADIUS}`;
  }
  const len = Math.hypot(dx, dy);
  const ux = dx / len;
  const uy = dy / len;
  return `M ${sx + ux * CIRCLE_RADIUS} ${sy + uy * CIRCLE_RADIUS} L ${tx - ux * CIRCLE_RADIUS} ${ty - uy * CIRCLE_RADIUS}`;
}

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

    const calculateRefPath: PathCalculator = useCallback(
      (sourcePos: ArrowPosition, targetPos: ArrowPosition) => {
        const centerY = (p: ArrowPosition) =>
          p.bottom === undefined ? p.top : (p.top + p.bottom) / 2;
        return bpyramidRefPath(
          sourcePos.centerX,
          centerY(sourcePos),
          targetPos.centerX,
          centerY(targetPos),
        );
      },
      [],
    );

    // Use shared hook for pre-rendered arrows
    const { allArrowData, svgWidth } = usePreRenderedArrows({
      containerRef,
      originRef: levelsRef,
      frames,
      getFrameTypeColor,
      // Same paths in both views: "Show All Refs" only changes which lines are drawn.
      calculatePath: calculateRefPath,
      lanes: NO_LANES,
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
          className="bpyramid-levels"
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
                  {/* The line's own color: `currentColor` drew every head in the text color. */}
                  <path d="M 0 0 L 6 3 L 0 6 z" fill="context-stroke" />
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
                return (
                  <g
                    key={`${arrow.sourceFrameIndex}-${arrow.targetFrameIndex}-${arrow.slotIndex}`}
                  >
                    <path
                      d={arrow.pathData}
                      fill="none"
                      stroke={arrow.color}
                      strokeWidth={isSelectedSource ? 1.5 : 1}
                      strokeOpacity={opacity}
                      visibility={isVisible ? "visible" : "hidden"}
                      pointerEvents={isVisible ? "visibleStroke" : "none"}
                      markerEnd="url(#bpyramid-arrowhead)"
                    >
                      <title>{`Frame ${arrow.sourceFrameIndex} → frame ${arrow.targetFrameIndex} (${arrow.label})`}</title>
                    </path>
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
