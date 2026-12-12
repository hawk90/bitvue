/**
 * QP Map Overlay Renderer
 *
 * F5: Shows quantization parameter heatmap using real parser data
 */

import type { OverlayRendererProps } from "../types";
import { getCssVar } from "../../../../utils/css";
import { drawInfoBadge, qpToColor } from "../utils/helpers";

export function QPMapOverlay({ ctx, width, frame }: OverlayRendererProps) {
  if (!frame.qp_grid) {
    // No QP data available - show message
    drawInfoBadge(
      ctx,
      width,
      ["QP data not available for this frame"],
      "12px sans-serif",
      getCssVar("--text-tooltip", "#fff"),
    );
    return;
  }

  const { qp, block_w, block_h, grid_w, grid_h, qp_min, qp_max } =
    frame.qp_grid;

  // One rectangle per run of equal QP along a row: the AV1 grid has a cell per 4x4 pixels
  // (#1008), 129,600 cells for 1080p, and neighbouring cells of one block share their QP.
  for (let row = 0; row < grid_h; row++) {
    const rowStart = row * grid_w;
    let col = 0;
    while (col < grid_w) {
      const qpVal = qp[rowStart + col];
      let end = col + 1;
      while (end < grid_w && qp[rowStart + end] === qpVal) end++;
      // Missing values (-1, or a grid shorter than grid_w * grid_h) are not drawn.
      if (qpVal !== -1 && qpVal !== undefined) {
        ctx.fillStyle = qpToColor(qpVal, qp_min, qp_max);
        ctx.fillRect(
          col * block_w,
          row * block_h,
          (end - col) * block_w,
          block_h,
        );
      }
      col = end;
    }
  }

  // Draw QP value indicator
  drawInfoBadge(
    ctx,
    width,
    [
      `QP: ${qp_min} - ${qp_max}`,
      // Short lines: the badge is drawn in frame pixels, and a 128-pixel-wide frame clips
      // anything much longer than "QP: 2 - 26".
      `Cells: ${grid_w}x${grid_h}`,
      `Cell: ${block_w}x${block_h} px`,
    ],
    "12px monospace",
    getCssVar("--text-tooltip", "#fff"),
  );
}
