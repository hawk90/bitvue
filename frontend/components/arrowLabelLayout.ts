/**
 * Places the labels of one frame's reference arrows so no two overlap (#981).
 *
 * Each label sits on its own arrow's horizontal run (`labelY` = the arrow's lane, see
 * `arrowLanes.ts`). Lanes are `spacingPerSlot` (6px) apart but a label chip is
 * `2 * ARROW_LABEL_HALF_HEIGHT` (14px) tall, so labels on nearby lanes share a band; centering every
 * label on its run's midpoint put e.g. `REF1,REF2,REF4,REF6` on top of `REF3,REF5` whenever the two
 * runs' midpoints were close. Here each label slides along its own run, away from the labels already
 * placed in its band, staying as close to the midpoint as it can; a label with no room for its full
 * text is cut to fit (`…`) or left out, with the full text in `title` for a hover tooltip.
 */

import { ARROW_LABEL_HALF_HEIGHT } from "./arrowLanes";

/** Width of one 9px monospace glyph and the chip's horizontal padding, as drawn by the views. */
export const ARROW_LABEL_CHAR_WIDTH = 5.5;
export const ARROW_LABEL_PADDING = 6;
/** Clearance between two chips in the same band, and between a chip and its run's two ends
 *  (the takeoff corner and the arrowhead). */
const GAP = 4;
/** Fewest characters (including the `…`) worth drawing for a cut label. */
const MIN_CUT_CHARS = 3;

export interface ArrowLabelInput {
  /** Arrow's full label, e.g. `REF1,REF2,REF4,REF6`. */
  label: string;
  /** Horizontal run's two ends (the run lies between them, in either order). */
  sourceX: number;
  targetX: number;
  /** The run's lane. */
  labelY: number;
  /** Where the label would go with no other label around (the run's midpoint). */
  preferredX: number;
}

export interface ArrowLabelPlacement {
  /** Chip center, or `null` when no room was left on the run for even a cut label. */
  x: number | null;
  /** Text to draw: the compact label, or a cut of it ending in `…`. */
  text: string;
  /** Chip width for `text`. */
  width: number;
  /** Full label for the tooltip. */
  title: string;
}

export function labelChipWidth(text: string): number {
  return text.length * ARROW_LABEL_CHAR_WIDTH + ARROW_LABEL_PADDING;
}

/**
 * `REF1,REF2,REF4,REF6` -> `REF1,2,4,6`: slots that share a target keep the name prefix once when
 * every name is `<letters><digits>` with the same letters. Other names are left as they are.
 */
export function compactArrowLabel(label: string): string {
  const parts = label.split(",");
  if (parts.length < 2) return label;
  const parsed = parts.map((p) => /^([A-Za-z_]+)(\d+)$/.exec(p));
  if (parsed.some((m) => m === null)) return label;
  const prefix = parsed[0]![1];
  if (parsed.some((m) => m![1] !== prefix)) return label;
  return `${prefix}${parsed.map((m) => m![2]).join(",")}`;
}

type Interval = [number, number];

/** `[lo, hi]` minus every interval in `blocked` (each clipped to it), in order. */
function freeIntervals(
  lo: number,
  hi: number,
  blocked: Interval[],
): Interval[] {
  const sorted = blocked
    .filter(([a, b]) => b > lo && a < hi)
    .sort((p, q) => p[0] - q[0]);
  const free: Interval[] = [];
  let cursor = lo;
  for (const [a, b] of sorted) {
    if (a > cursor) free.push([cursor, a]);
    cursor = Math.max(cursor, b);
  }
  if (cursor < hi) free.push([cursor, hi]);
  return free;
}

/**
 * Lays out one frame's labels; returns one placement per input, in input order. Labels are placed
 * lane by lane from the shallowest (nearest target), which keeps the short near labels at their
 * midpoints and moves the long far runs' labels, which have the most room.
 */
export function layoutArrowLabels(
  inputs: readonly ArrowLabelInput[],
): ArrowLabelPlacement[] {
  const out: ArrowLabelPlacement[] = new Array(inputs.length);
  const placed: { left: number; right: number; y: number }[] = [];
  const order = inputs
    .map((_, i) => i)
    .sort((a, b) => inputs[a]!.labelY - inputs[b]!.labelY);

  for (const i of order) {
    const input = inputs[i]!;
    const text = compactArrowLabel(input.label);
    const width = labelChipWidth(text);
    const runLo = Math.min(input.sourceX, input.targetX) + GAP;
    const runHi = Math.max(input.sourceX, input.targetX) - GAP;
    // Chips whose vertical extent meets this one's: those are the ones it must not overlap.
    const blocked: Interval[] = placed
      .filter((p) => Math.abs(p.y - input.labelY) < 2 * ARROW_LABEL_HALF_HEIGHT)
      .map((p) => [p.left - GAP, p.right + GAP]);
    const free = freeIntervals(runLo, runHi, blocked);

    // Full text: the free stretch that lets the chip's center get closest to the preferred point.
    let best: { x: number; distance: number } | null = null;
    for (const [a, b] of free) {
      if (b - a < width) continue;
      const x = Math.min(
        Math.max(input.preferredX, a + width / 2),
        b - width / 2,
      );
      const distance = Math.abs(x - input.preferredX);
      if (!best || distance < best.distance) best = { x, distance };
    }

    let placement: ArrowLabelPlacement;
    if (best) {
      placement = { x: best.x, text, width, title: input.label };
    } else {
      // No stretch holds the whole text: cut it to the widest stretch, or leave it out.
      const widest = free.reduce<Interval | null>(
        (w, iv) => (!w || iv[1] - iv[0] > w[1] - w[0] ? iv : w),
        null,
      );
      const chars = widest
        ? Math.floor(
            (widest[1] - widest[0] - ARROW_LABEL_PADDING) /
              ARROW_LABEL_CHAR_WIDTH,
          )
        : 0;
      if (widest && chars >= MIN_CUT_CHARS) {
        const cut = `${text.slice(0, chars - 1)}…`;
        const cutWidth = labelChipWidth(cut);
        placement = {
          x: (widest[0] + widest[1]) / 2,
          text: cut,
          width: cutWidth,
          title: input.label,
        };
      } else {
        placement = { x: null, text: "", width: 0, title: input.label };
      }
    }

    out[i] = placement;
    if (placement.x !== null) {
      placed.push({
        left: placement.x - placement.width / 2,
        right: placement.x + placement.width / 2,
        y: input.labelY,
      });
    }
  }
  return out;
}
