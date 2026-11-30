/**
 * QP overlay of the Bitrate Graph (#635): a line over the size bars on a secondary axis.
 *
 * Pure geometry, kept out of the component so the "no QP -> break the line" rule is testable. The
 * overlay's SVG uses a `0 0 <frame count> QP_MAX` viewBox with y pointing up the screen reversed,
 * so a point is `x = bar index + 0.5` (the bar's centre) and `y = QP_MAX - qp`.
 */

import type { GraphFrame } from "../services/electronBridgeService";

/** AV1 `base_q_idx` range; the secondary axis spans 0..QP_MAX. */
export const QP_MAX = 255;

/** Labels of the secondary axis, bottom to top. */
export const QP_AXIS_TICKS = [0, 128, 255] as const;

export interface QpPoint {
  x: number;
  y: number;
}

/** True when at least one frame carries a QP (a stream of only repeated frames has none). */
export function hasAnyQp(frames: GraphFrame[]): boolean {
  return frames.some((f) => typeof f.qp === "number");
}

/** Runs of consecutive frames that have a QP. A frame without one (show_existing_frame) ends the
 *  current run, so the line is cut there instead of dropping to 0 or bridging the gap. */
export function qpSegments(frames: GraphFrame[]): QpPoint[][] {
  const segments: QpPoint[][] = [];
  let current: QpPoint[] = [];
  frames.forEach((f, i) => {
    if (typeof f.qp === "number") {
      const qp = Math.min(Math.max(f.qp, 0), QP_MAX);
      current.push({ x: i + 0.5, y: QP_MAX - qp });
    } else if (current.length > 0) {
      segments.push(current);
      current = [];
    }
  });
  if (current.length > 0) segments.push(current);
  return segments;
}

/** SVG path data for one run; a lone frame becomes a short horizontal tick (a one-point
 *  polyline draws nothing). */
export function segmentPath(segment: QpPoint[]): string {
  if (segment.length === 1) {
    const { x, y } = segment[0];
    return `M${x - 0.3} ${y}L${x + 0.3} ${y}`;
  }
  return segment.map((p, i) => `${i === 0 ? "M" : "L"}${p.x} ${p.y}`).join("");
}
