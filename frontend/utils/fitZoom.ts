/**
 * Fit-to-area zoom for the player (#952): the largest zoom at which a `frame` picture fits
 * entirely inside a `container` box, clamped to [minZoom, maxZoom].
 *
 * Returns null when either box has no usable size (0, negative, NaN, Infinity), so the caller
 * keeps its current zoom instead of jumping to the clamp limit while the layout is not measured
 * yet (a hidden panel reports 0 x 0).
 */
export interface Size {
  width: number;
  height: number;
}

export function computeFitZoom(
  container: Size,
  frame: Size,
  minZoom: number,
  maxZoom: number,
): number | null {
  const usable = (n: number) => Number.isFinite(n) && n > 0;
  if (
    !usable(container.width) ||
    !usable(container.height) ||
    !usable(frame.width) ||
    !usable(frame.height)
  ) {
    return null;
  }
  const fit = Math.min(
    container.width / frame.width,
    container.height / frame.height,
  );
  return Math.max(minZoom, Math.min(maxZoom, fit));
}
