/**
 * VVC Inverse Map (LMCS) Renderer
 *
 * F6 mode for VVC: the LMCS (Luma Mapping with Chroma Scaling) inverse-mapping
 * function per CTU. The LMCS APS data (lmcs_data(), 7.3.2.19) is not parsed, so
 * this mode draws no cell -- a mapping estimated from anything else (for example
 * the QP grid) would be a made-up value. It says so instead; the LMCS APS and the
 * picture header / slice header LMCS switches are in the syntax tree.
 *
 * When the mapping is parsed and sent via a dedicated `lmcs_grid` field on
 * FrameInfo, this renderer will draw it.
 */

import type { OverlayRendererProps } from "../types";
import { drawCornerNotice } from "../utils/drawing";

/** Short: the notice is drawn in picture pixels, so a long line is cut on a small picture. */
export const LMCS_NOT_EXTRACTED = "LMCS: not parsed";

export function VvcInverseMapRenderer({ ctx }: OverlayRendererProps) {
  drawCornerNotice(ctx, LMCS_NOT_EXTRACTED, 140);
}
