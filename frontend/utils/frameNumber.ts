/**
 * Frame numbers as the user sees and types them.
 *
 * Every panel shows the 0-based frame index (#706): the same number the sidecar's `frame_index`,
 * the CLI's `--frame`, the MCP tools, the Stream Tree (`Frame #6`), the filmstrip labels and the
 * `D:`/`C:` badges use. The toolbar box, status bar, timeline header, INFO panel, Go to Frame
 * dialog and A/B labels used to add 1, so one frame read as 6 in some panels and 7 in others, and
 * a number copied from one panel into the toolbar box landed one frame off. The frame count stays
 * a count: frame 6 of a 12-frame stream reads `6 / 12` (valid numbers are 0..11).
 */

/** The number shown for a frame index. */
export function formatFrameNumber(index: number): string {
  return String(index);
}

/** `index / total`, e.g. `6 / 12` for the seventh of twelve frames. */
export function formatFramePosition(
  index: number,
  totalFrames: number,
): string {
  return `${formatFrameNumber(index)} / ${totalFrames}`;
}

/** Highest frame number a stream of `totalFrames` frames has (0 for an empty stream). */
export function lastFrameNumber(totalFrames: number): number {
  return Math.max(0, totalFrames - 1);
}

/**
 * The frame index a typed frame number refers to, or `null` when the text is not a whole
 * number in `0..totalFrames - 1` (empty, negative, fractional, exponent form, out of range, or
 * any number at all for an empty stream).
 */
export function parseFrameNumber(
  text: string,
  totalFrames: number,
): number | null {
  const trimmed = text.trim();
  if (!/^\d+$/.test(trimmed)) return null;
  const index = Number(trimmed);
  return index < totalFrames ? index : null;
}
