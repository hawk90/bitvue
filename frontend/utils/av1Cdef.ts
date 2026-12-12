/**
 * AV1 CDEF block helpers shared by the AV1 Features view and the F6 CDEF overlay (#983).
 *
 * What the sidecar sends per 8x8 block is what the bitstream says (spec 5.11.56, 7.15.1): which
 * frame-header strength set its 64x64 unit uses (`cdefIdx`, -1 when the unit coded none) and
 * whether all four of its 4x4 units are skipped. The filter direction and variance are not sent:
 * the decoder computes them from the reconstructed pixels before CDEF, which bitvue does not have.
 */

export interface CdefStrengthSet {
  yPrimary: number;
  ySecondary: number;
  uvPrimary: number;
  uvSecondary: number;
}

export interface CdefBlockInfo {
  x: number;
  y: number;
  size: number;
  cdefIdx: number;
  skip: boolean;
}

/** How spec 7.15.1 treats a block: filtered with its unit's set, skipped (all four 4x4 units
 *  skip), or in a 64x64 unit that coded no strength set (every block in it skipped). */
export type CdefBlockState = "filtered" | "skip" | "unset";

export function cdefBlockState(block: {
  cdefIdx: number;
  skip: boolean;
}): CdefBlockState {
  if (block.cdefIdx < 0) return "unset";
  return block.skip ? "skip" : "filtered";
}

/** One solid colour per strength set (`cdef_idx` 0-7): muted, distinct hues, no gradient. */
export const CDEF_SET_COLORS: readonly string[] = [
  "rgb(70, 130, 180)",
  "rgb(205, 133, 63)",
  "rgb(80, 160, 100)",
  "rgb(160, 100, 170)",
  "rgb(190, 80, 80)",
  "rgb(70, 160, 160)",
  "rgb(180, 170, 70)",
  "rgb(200, 110, 150)",
];
/** A block of a unit with a strength set that is skipped: not filtered. */
export const CDEF_SKIP_COLOR = "rgb(110, 110, 110)";
/** A block of a unit without a strength set: not filtered. */
export const CDEF_UNSET_COLOR = "rgb(55, 55, 55)";

export function cdefBlockFill(block: {
  cdefIdx: number;
  skip: boolean;
}): string {
  switch (cdefBlockState(block)) {
    case "filtered":
      return CDEF_SET_COLORS[block.cdefIdx & 7];
    case "skip":
      return CDEF_SKIP_COLOR;
    default:
      return CDEF_UNSET_COLOR;
  }
}

/** `Y pri/sec, UV pri/sec` of a set. */
export function formatCdefSet(set: CdefStrengthSet): string {
  return `Y ${set.yPrimary}/${set.ySecondary}, UV ${set.uvPrimary}/${set.uvSecondary}`;
}

/** Hover text of a block. */
export function cdefBlockTitle(
  block: CdefBlockInfo,
  strengths: readonly CdefStrengthSet[],
): string {
  const at = `Block (${block.x}, ${block.y})`;
  switch (cdefBlockState(block)) {
    case "unset":
      return `${at}\nNo strength set: every block of its 64x64 unit is skipped\nNot filtered`;
    case "skip": {
      const set = strengths[block.cdefIdx];
      const sets = set ? ` (${formatCdefSet(set)})` : "";
      return `${at}\nStrength set ${block.cdefIdx}${sets}\nSkipped: not filtered`;
    }
    default: {
      const set = strengths[block.cdefIdx];
      const sets = set ? ` (${formatCdefSet(set)})` : "";
      return `${at}\nStrength set ${block.cdefIdx}${sets}\nFiltered`;
    }
  }
}

/** Counts of each state, for the stats row. */
export function countCdefStates(
  blocks: readonly { cdefIdx: number; skip: boolean }[],
): Record<CdefBlockState, number> {
  const counts: Record<CdefBlockState, number> = {
    filtered: 0,
    skip: 0,
    unset: 0,
  };
  for (const b of blocks) counts[cdefBlockState(b)] += 1;
  return counts;
}

/** Plain-language note for a `block_status` other than `complete`, or null. */
export function cdefBlockStatusNote(
  status: "complete" | "partial" | "unavailable",
): string | null {
  switch (status) {
    case "partial":
      return "The decode stopped part-way: blocks it did not reach are not drawn";
    case "unavailable":
      return "Per-block CDEF data is unavailable for this frame (its tile data was not decoded)";
    default:
      return null;
  }
}
