/**
 * usePreRenderedArrows Hook
 *
 * Shared hook for managing pre-rendered reference arrows.
 * Pre-calculates all arrow paths once at mount, then controls visibility via frame index.
 * Used by both ThumbnailsView and BPyramidTimeline for optimal performance.
 */

import { useRef, useEffect, useState, useCallback } from "react";
import { type ArrowLanes, laneOffset } from "./arrowLanes";

export interface ArrowData {
  sourceFrameIndex: number;
  targetFrameIndex: number;
  slotIndex: number;
  label: string;
  color: string;
  pathData: string;
  sourceX: number;
  sourceY: number;
  /** Where the line's horizontal run ends (the target frame's center): with `sourceX` it bounds
   *  where `arrowLabelLayout.ts` may slide this arrow's label to (#981). */
  targetX: number;
  /** Midpoint of the line's horizontal run: the label is drawn there, breaking the line. */
  labelX: number;
  labelY: number;
}

export interface ArrowPosition {
  centerX: number;
  top: number;
  bottom?: number;
}

/**
 * Base frame info interface to avoid circular dependencies
 * Extracted from FrameInfo for shared use across components
 */
export interface FrameInfoBase {
  frame_index: number;
  frame_type: string;
  size: number;
  ref_frames?: number[];
  ref_slots?: number[];
  ref_slot_info?: Array<{ name: string }>;
}

/**
 * Path calculator function type
 * Components can provide their own path calculation logic
 */
export type PathCalculator = (
  sourcePos: ArrowPosition,
  targetPos: ArrowPosition,
  sourceFrame: FrameInfoBase,
  targetFrame: FrameInfoBase,
  slotIndex: number,
) => string;

interface UsePreRenderedArrowsProps {
  containerRef: React.RefObject<HTMLDivElement | null>;
  /** Element whose padding box the arrow SVG is absolutely positioned in, i.e. the origin of the
   * SVG's coordinates. Defaults to `containerRef`. Needed when the SVG sits in a different
   * element from the one the frames are queried in (#702: B-Pyramid). */
  originRef?: React.RefObject<HTMLElement | null>;
  frames: FrameInfoBase[];
  getFrameTypeColor: (frameType: string) => string;
  calculatePath: PathCalculator;
  /** Lanes `calculatePath` draws each slot's horizontal segment on; labels are placed on the same
   * lane (see `arrowLanes.ts`). */
  lanes: ArrowLanes;
  enabled: boolean;
  /** Value that, when changed, forces arrows to be recalculated even though `frames` itself is
   * the same reference -- needed for virtualized views where only a sliding window of frames is
   * actually mounted in the DOM at any given time, so a one-time-at-mount measurement goes stale
   * as the window scrolls (previously-measured elements unmount, newly-visible ones never get
   * measured). Omit for non-virtualized views, which keep the original mount-once behavior. */
  recalcKey?: string | number;
}

/**
 * `el`'s border-box offset from `origin`'s padding box, in layout pixels: unaffected by scrolling
 * and by transforms (the thumbnail strip's `scaleX` zoom), unlike `getBoundingClientRect()`.
 * `el.offsetLeft` alone is relative to `el.offsetParent`, which is `origin` only when nothing
 * positioned sits between them (#702: B-Pyramid's circles are inside a positioned track row, so
 * every arrow was drawn the width of the level-label column too far left).
 */
export function offsetWithin(
  el: HTMLElement,
  origin: HTMLElement,
): { left: number; top: number } {
  if (el.offsetParent === origin) {
    return { left: el.offsetLeft, top: el.offsetTop };
  }
  const fromPage = (start: HTMLElement) => {
    let left = 0;
    let top = 0;
    let cur: HTMLElement | null = start;
    while (cur) {
      left += cur.offsetLeft;
      top += cur.offsetTop;
      const parent = cur.offsetParent as HTMLElement | null;
      if (parent) {
        left += parent.clientLeft;
        top += parent.clientTop;
      }
      cur = parent;
    }
    return { left, top };
  };
  const a = fromPage(el);
  const o = fromPage(origin);
  return {
    left: a.left - o.left - origin.clientLeft,
    top: a.top - o.top - origin.clientTop,
  };
}

/**
 * Extract reference frame indices from a frame
 */
function extractRefFrameIndices(frame: FrameInfoBase): number[] {
  if (frame.ref_frames && frame.ref_frames.length > 0) {
    return frame.ref_frames;
  }
  return [];
}

/**
 * Get slot label for reference
 */
function getSlotLabel(frame: FrameInfoBase, slotIdx: number): string {
  if (frame.ref_slot_info && slotIdx < frame.ref_slot_info.length) {
    return frame.ref_slot_info[slotIdx].name;
  } else if (frame.ref_slots && slotIdx < frame.ref_slots.length) {
    const slotIndex = frame.ref_slots[slotIdx];
    return `SLOT${slotIndex}`;
  }
  return `REF${slotIdx}`;
}

/**
 * Main hook for pre-rendered arrows
 */
export function usePreRenderedArrows({
  containerRef,
  originRef,
  frames,
  getFrameTypeColor,
  calculatePath,
  lanes,
  enabled,
  recalcKey,
}: UsePreRenderedArrowsProps) {
  const [allArrowData, setAllArrowData] = useState<ArrowData[]>([]);
  const [svgWidth, setSvgWidth] = useState(0);
  // Deepest stack of same-source arrows seen across the currently mounted frames (post-dedup) --
  // callers use this to reserve exactly as much vertical room as the *real* data needs (0 slots
  // apart when nothing references anything, up to AV1's real 7-slot max), instead of a hardcoded
  // constant that either wastes space for simple streams or clips a genuinely 7-deep one. Computed
  // from the whole mounted window (not just the selected frame) so switching between two
  // already-mounted frames never needs a reflow/jump.
  const [maxStackDepth, setMaxStackDepth] = useState(0);
  const arrowsCalculatedRef = useRef(false);
  const lastRecalcKeyRef = useRef(recalcKey);

  /**
   * Calculate all arrow paths from DOM positions
   */
  const calculateArrows = useCallback((): {
    arrows: ArrowData[];
    maxStackDepth: number;
  } => {
    const container = containerRef.current;
    if (!container || frames.length === 0)
      return { arrows: [], maxStackDepth: 0 };

    const arrows: ArrowData[] = [];
    const framePositions = new Map<number, ArrowPosition>();

    const origin = originRef?.current ?? container;
    // Measure frame positions. Deliberately offset-based (`offsetWithin`: position relative to
    // `origin`, where the arrow SVG is positioned), NOT
    // `getBoundingClientRect()`-based viewport math. `getBoundingClientRect()` is
    // scroll-POSITION-relative (viewport-visible coordinates) -- fine for two elements measured
    // at the same instant when both happen to be on-screen, but breaks down the moment a target
    // (e.g. a reference to frame 0) is scrolled out of the currently-visible area: its rect ends
    // up far off-screen (a large negative `centerX` was actually observed via real debug
    // instrumentation, not a hunch), even though the element is genuinely mounted and its
    // *content-space* position is perfectly well-defined. `offsetLeft`/`offsetTop` describe that
    // content-space position directly and are unaffected by the container's current `scrollLeft`,
    // so an arrow to an off-screen-but-mounted target still gets a correct (if currently
    // off-screen) path -- exactly what's needed once the target scrolls into view.
    frames.forEach((frame) => {
      const el = container.querySelector(
        `[data-frame-index="${frame.frame_index}"]`,
      ) as HTMLElement;
      if (!el) return;

      const { left, top } = offsetWithin(el, origin);
      const pos: ArrowPosition = {
        centerX: left + el.offsetWidth / 2,
        top,
        bottom: top + el.offsetHeight,
      };

      framePositions.set(frame.frame_index, pos);
    });

    // Calculate arrows for all frames
    // Stacking depth is tracked separately for backward references (target frame index < source
    // -- the overwhelming majority: I/P frames and most B-frame refs) and forward references
    // (target > source -- B-frames referencing a not-yet-displayed future frame). The two groups'
    // lines diverge in opposite horizontal directions the moment they leave the source, so they
    // never visually compete for the same vertical band and don't need to share one stack --
    // sharing one caused a frame with e.g. 4 backward + 3 forward refs to reserve a 7-deep tower
    // when neither direction is actually more than 4 deep on its own.
    let maxBackwardOrdinal = -1;
    let maxForwardOrdinal = -1;
    frames.forEach((frame) => {
      const refFrameIndices = extractRefFrameIndices(frame);
      if (refFrameIndices.length === 0) return;

      const sourcePos = framePositions.get(frame.frame_index);
      if (!sourcePos) return;

      // AV1 has up to 7 real reference *slots* (LAST/LAST2/LAST3/GOLDEN/BWDREF/ALTREF2/ALTREF),
      // and it's normal -- not a data bug -- for several of them to point at the exact same
      // real frame (e.g. GOLDEN and ALTREF both reusing the same long-term DPB slot). Drawing one
      // arrow per raw slot then draws fully overlapping duplicate lines for the same target;
      // group by target frame index first so each real target gets exactly one arrow, with a
      // combined label ("REF4,5") for the slots that share it. Found via real interactive
      // testing: frame 69's real 7 slots were `[68,67,66,60,0,0,61]` (two of them both `0`).
      const slotsByTarget = new Map<number, number[]>();
      refFrameIndices.forEach((refIdx, slotIdx) => {
        const existing = slotsByTarget.get(refIdx);
        if (existing) {
          existing.push(slotIdx);
        } else {
          slotsByTarget.set(refIdx, [slotIdx]);
        }
      });

      // Stacking ordinal among this frame's *unique* targets (not the raw 0-6 slot index) --
      // deduping means a frame with duplicate slots needs fewer stacked lines than its raw slot
      // count, so this can be smaller than `REFS_PER_FRAME - 1`. Tracked per-direction (see
      // above) rather than as one shared counter.
      let backwardOrdinal = 0;
      let forwardOrdinal = 0;
      // Nearest target first within each direction: the nearest gets the shallowest lane and the
      // farthest the deepest. With the takeoff fan below (deeper lane takes off farther from the
      // travel direction) this makes the lines nest, so none of them cross.
      const targetsNearestFirst = [...slotsByTarget.entries()].sort(
        (a, b) =>
          Math.abs(a[0] - frame.frame_index) -
          Math.abs(b[0] - frame.frame_index),
      );
      targetsNearestFirst.forEach(([refIdx, slotIndices]) => {
        const targetPos = framePositions.get(refIdx);
        if (!targetPos) return; // target frame isn't mounted in the current (possibly
        // virtualized) window -- see VirtualizedThumbnailsView's window-widening for the fix that
        // covers the common near-distance case; a still-missing very-distant reference (e.g. AV1
        // streams that keep frame 0 as a rolling backup reference for the whole file) is a
        // deliberate, documented boundary, not silently dropped data -- the frame's full
        // `ref_frames` list is still surfaced via its real hover tooltip regardless of whether an
        // on-canvas arrow could be drawn for it.

        const refFrame = frames.find((f) => f.frame_index === refIdx);
        if (!refFrame) return;

        // AV1 references are almost always backward (5.9.2 requires already-decoded pictures),
        // but B-frames can hold a forward-in-index reference to a future frame that was actually
        // *decoded* earlier in bitstream order -- either way, "which side does this line's
        // horizontal segment travel toward" is what determines whether it competes for vertical
        // room with the other group.
        const isForward = refIdx > frame.frame_index;
        const arrowOrdinal = isForward ? forwardOrdinal : backwardOrdinal;

        const label = slotIndices.map((s) => getSlotLabel(frame, s)).join(",");
        const pathData = calculatePath(
          sourcePos,
          targetPos,
          frame,
          refFrame,
          arrowOrdinal,
        );

        // Label position -- must land ON this arrow's own horizontal line segment, not float
        // between it and the card. `calculatePath` (the caller-supplied path fn) draws that
        // segment at `sourceBottom + verticalOffset`; using half that offset here put every
        // slot's label in a shared band only spacingPerSlot/2 (6px) apart, misaligned with -- and
        // overlapping -- every line but its own (found via real interactive testing, not just a
        // screenshot: reported as "line and label don't line up at all" after clicking a 3rd
        // reference-bearing frame). The caller's `lanes` (the same ones its `calculatePath`
        // draws on, see `arrowLanes.ts`) gives each label its own line's offset. Uses
        // `arrowOrdinal` (this frame's unique-target index), matching what `calculatePath` was given.
        const verticalOffset = laneOffset(lanes, arrowOrdinal);
        // Fan the takeoff point out from the source frame's center instead of every stacked
        // line sharing the exact same X -- previously all of a frame's arrows (up to 7 for AV1)
        // dropped straight down from one shared pixel before turning, reading as a single thick
        // "trunk" that only separated into a comb of lines well below the frame. Leaning each
        // slot's takeoff a little further toward the direction it's actually traveling (must
        // match the `calculateThumbnailPath`/`calculateBelowPath` implementations in
        // ThumbnailsView/VirtualizedThumbnailsView/BPyramidTimeline, which draw the corresponding
        // vertical segment) turns that single trunk into a visible fan, and reads naturally since
        // each line is already leaning the way it's about to turn.
        const fanSpacing = 6;
        const sourceX =
          sourcePos.centerX + (isForward ? -1 : 1) * arrowOrdinal * fanSpacing;
        const sourceY = sourcePos.bottom ?? sourcePos.top;
        const labelY = sourceY + verticalOffset;
        const labelX = (sourceX + targetPos.centerX) / 2;

        arrows.push({
          sourceFrameIndex: frame.frame_index,
          targetFrameIndex: refIdx,
          slotIndex: arrowOrdinal,
          label,
          color: getFrameTypeColor(refFrame.frame_type),
          pathData,
          sourceX,
          sourceY,
          targetX: targetPos.centerX,
          labelX,
          labelY,
        });
        if (isForward) {
          maxForwardOrdinal = Math.max(maxForwardOrdinal, arrowOrdinal);
          forwardOrdinal++;
        } else {
          maxBackwardOrdinal = Math.max(maxBackwardOrdinal, arrowOrdinal);
          backwardOrdinal++;
        }
      });
    });

    // The two directions' stacks render independently (see above), so the room to reserve is
    // however deep the taller of the two gets, not their sum.
    const maxStackDepth = Math.max(maxBackwardOrdinal, maxForwardOrdinal) + 1;
    return { arrows, maxStackDepth };
  }, [
    containerRef,
    originRef,
    frames,
    getFrameTypeColor,
    calculatePath,
    lanes,
  ]);

  /**
   * One-time calculation of arrow paths from DOM positions
   */
  useEffect(() => {
    const keyChanged = recalcKey !== lastRecalcKeyRef.current;
    if (
      (arrowsCalculatedRef.current && !keyChanged) ||
      !enabled ||
      frames.length === 0
    )
      return;

    const timer = setTimeout(() => {
      const container = containerRef.current;
      if (!container) return;

      const { arrows, maxStackDepth: depth } = calculateArrows();

      setAllArrowData(arrows);
      setMaxStackDepth(depth);
      arrowsCalculatedRef.current = true;
      lastRecalcKeyRef.current = recalcKey;

      // Set SVG width to cover entire scrollable content
      if (container.scrollWidth > 0) {
        setSvgWidth(container.scrollWidth);
      }
    }, 100);

    return () => clearTimeout(timer);
  }, [frames, enabled, calculateArrows, containerRef, recalcKey]);

  /**
   * Update SVG width on resize
   */
  useEffect(() => {
    const updateSvgWidth = () => {
      const container = containerRef.current;
      if (container && allArrowData.length > 0) {
        setSvgWidth(container.scrollWidth);
      }
    };

    updateSvgWidth();
    window.addEventListener("resize", updateSvgWidth);
    return () => window.removeEventListener("resize", updateSvgWidth);
  }, [allArrowData.length, containerRef]);

  return {
    allArrowData,
    svgWidth,
    maxStackDepth,
    isReady: arrowsCalculatedRef.current,
  };
}
