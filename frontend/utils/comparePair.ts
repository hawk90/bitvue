/**
 * The A/B frame pair the compare diff uses: exactly the frames the two players show (#714).
 * The diff used to send only A's index and let the sidecar pick the PTS-aligned B frame, so with
 * Sync Off (or B moved on its own) the map compared A with a frame that was not on screen -- the
 * same clip opened twice gave an all-zero map while the players showed different pictures.
 */
import type { FrameInfo } from "../types/video";

export interface DisplayedPair {
  frameA: FrameInfo;
  frameB: FrameInfo;
}

/** The frames at the two players' cursors, or `null` when either cursor is past its stream's
 *  end (no picture on that side, so nothing to diff). Sync mode and offset only decide where the
 *  B cursor is; they do not change which pair is diffed. */
export function displayedDiffPair(
  framesA: readonly FrameInfo[],
  framesB: readonly FrameInfo[],
  currentFrameA: number,
  currentFrameB: number,
): DisplayedPair | null {
  const frameA = framesA[currentFrameA];
  const frameB = framesB[currentFrameB];
  if (!frameA || !frameB) return null;
  return { frameA, frameB };
}

/** True when B shows a frame other than the PTS-aligned one for A's current frame: the
 *  alignment quality (Exact/Nearest/Gap) then describes a frame that is not on screen. */
export function isOffAlignment(
  alignedFrameB: number | null | undefined,
  currentFrameB: number,
): boolean {
  return (
    alignedFrameB !== null &&
    alignedFrameB !== undefined &&
    alignedFrameB !== currentFrameB
  );
}
