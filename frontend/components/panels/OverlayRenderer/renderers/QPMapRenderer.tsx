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
  // The value that marks a cell with no QP: -1 for AV1, i16::MIN for H.264 (whose QP_Y can be
  // -1). Such cells are not drawn -- no data, never a default QP.
  const missing = frame.qp_grid.missing ?? -1;

  // One rectangle per run of equal QP along a row: the AV1 grid has a cell per 4x4 pixels
  // (#1008), 129,600 cells for 1080p, and neighbouring cells of one block share their QP.
  let missingCells = 0;
  for (let row = 0; row < grid_h; row++) {
    const rowStart = row * grid_w;
    let col = 0;
    while (col < grid_w) {
      const qpVal = qp[rowStart + col];
      let end = col + 1;
      while (end < grid_w && qp[rowStart + end] === qpVal) end++;
      // Missing values (the marker, or a grid shorter than grid_w * grid_h) are not drawn.
      if (qpVal !== missing && qpVal !== undefined) {
        ctx.fillStyle = qpToColor(qpVal, qp_min, qp_max);
        ctx.fillRect(
          col * block_w,
          row * block_h,
          (end - col) * block_w,
          block_h,
        );
      } else {
        missingCells += end - col;
      }
      col = end;
    }
  }

  const total = grid_w * grid_h;
  // Draw QP value indicator. Short lines: the badge is drawn in frame pixels, and a
  // 128-pixel-wide frame clips anything much longer than "QP: 2 - 26".
  const lines =
    missingCells === total ? ["QP: no data"] : [`QP: ${qp_min} - ${qp_max}`];
  lines.push(`Cells: ${grid_w}x${grid_h}`, `Cell: ${block_w}x${block_h} px`);
  if (missingCells > 0 && missingCells < total) {
    lines.push(`No data: ${missingCells}`);
  }
  drawInfoBadge(
    ctx,
    width,
    lines,
    "12px monospace",
    getCssVar("--text-tooltip", "#fff"),
  );
}
