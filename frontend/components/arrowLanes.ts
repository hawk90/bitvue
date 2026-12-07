/**
 * Vertical lanes for the stacked "down, across, up" reference arrows below a frame row.
 *
 * Lane `n`'s horizontal segment sits at `bottom + baseOffset + n * spacingPerSlot`. The path
 * calculator that draws a line and `usePreRenderedArrows`, which places that line's label, must use
 * the same lanes, or the label floats off its line; the view reserving room below the cards must
 * use them too, or the deepest lane is clipped (#686).
 */
export interface ArrowLanes {
  baseOffset: number;
  spacingPerSlot: number;
}

/** Thumbnail filmstrip lanes (#686: was 30/12, which needed ~190px at depth 6 against ~103px of
 * visible panel at the default window size). */
export const THUMBNAIL_ARROW_LANES: ArrowLanes = {
  baseOffset: 14,
  spacingPerSlot: 6,
};

/** Half the height of a label's background chip, which is centered on its lane. */
export const ARROW_LABEL_HALF_HEIGHT = 7;

export function laneOffset(lanes: ArrowLanes, slotIndex: number): number {
  return lanes.baseOffset + slotIndex * lanes.spacingPerSlot;
}

/** Room to reserve below the cards: down to the bottom of the deepest lane's label chip, plus 1px. */
export function arrowAreaHeight(
  lanes: ArrowLanes,
  maxStackDepth: number,
): number {
  return maxStackDepth > 0
    ? laneOffset(lanes, maxStackDepth - 1) + ARROW_LABEL_HALF_HEIGHT + 1
    : 0;
}
