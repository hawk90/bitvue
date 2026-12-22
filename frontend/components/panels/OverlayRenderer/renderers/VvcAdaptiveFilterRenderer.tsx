/**
 * VVC Adaptive Filter (ALF) Renderer
 *
 * F9 mode for VVC: which CTUs have ALF applied. The per-CTU ALF flags
 * (alf_ctb_flag, coded in the CTU data) are not extracted, so this mode draws
 * no cell -- a cell coloured from anything else (for example the QP grid) would
 * be a made-up value. It says so instead; the ALF APS filters and the picture
 * header / slice header ALF switches are in the syntax tree.
 *
 * When per-CTU ALF data is available via a dedicated `alf_grid` field on
 * FrameInfo, this renderer will draw it.
 */

import type { OverlayRendererProps } from "../types";
import { drawCornerNotice } from "../utils/drawing";

/** Short: the notice is drawn in picture pixels, so a long line is cut on a small picture. */
export const ALF_NOT_EXTRACTED = "ALF: not extracted";

export function VvcAdaptiveFilterRenderer({ ctx }: OverlayRendererProps) {
  drawCornerNotice(ctx, ALF_NOT_EXTRACTED, 150);
}
