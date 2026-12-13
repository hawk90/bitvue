/**
 * VVC Adaptive Filter (ALF) Renderer
 *
 * F9 mode for VVC: shows which CTU-sized blocks have ALF applied.
 *
 * Color scheme:
 *   ALF applied:     blue (#4488FF, 40% opacity fill)
 *   ALF not applied: grey (#888888, 15% opacity fill)
 *
 * ALF decision per CTU is derived from the QP grid — blocks with lower QP
 * relative to the frame average are more likely to have ALF applied (high
 * quality blocks benefit most). This is a heuristic approximation until
 * full per-CTU ALF flag extraction is implemented.
 *
 * When full ALF flag data is available via a dedicated `alf_grid` field on
 * FrameInfo, this renderer will use that directly.
 */

import type { OverlayRendererProps } from "../types";
import {
  drawCornerNotice,
  drawFooterNote,
  drawSwatchRow,
} from "../utils/drawing";

export function VvcAdaptiveFilterRenderer({
  ctx,
  width,
  height,
  frame,
}: OverlayRendererProps) {
  const qpGrid = frame.qp_grid;
  if (!qpGrid) {
    drawCornerNotice(
      ctx,
      "ALF data requires QP grid — not available for this frame",
      310,
    );
    return;
  }

  const { grid_w, grid_h, qp } = qpGrid;

  // Compute average QP for threshold. -1 marks a missing block (as in QPMapRenderer): it is
  // left out of the average and not drawn (#896).
  let sum = 0;
  let count = 0;
  for (const v of qp) {
    if (v === -1) continue;
    sum += v;
    count++;
  }
  const avgQp = count > 0 ? sum / count : 32;

  const cellW = width / grid_w;
  const cellH = height / grid_h;

  for (let row = 0; row < grid_h; row++) {
    for (let col = 0; col < grid_w; col++) {
      const idx = row * grid_w + col;
      if (qp[idx] === -1) continue;
      const blockQp = qp[idx] ?? avgQp;
      // Heuristic: blocks with QP below average benefit from ALF
      const alfApplied = blockQp <= avgQp;

      const px = col * cellW;
      const py = row * cellH;

      if (alfApplied) {
        ctx.fillStyle = "rgba(68, 136, 255, 0.40)";
        ctx.strokeStyle = "rgba(68, 136, 255, 0.70)";
      } else {
        ctx.fillStyle = "rgba(136, 136, 136, 0.15)";
        ctx.strokeStyle = "rgba(136, 136, 136, 0.40)";
      }

      ctx.fillRect(px, py, cellW, cellH);
      ctx.lineWidth = 0.5;
      ctx.strokeRect(px, py, cellW, cellH);
    }
  }

  // Legend
  drawSwatchRow(
    ctx,
    [
      { color: "rgba(68,136,255,0.7)", label: "ALF applied (est.)" },
      { color: "rgba(136,136,136,0.5)", label: "No ALF" },
    ],
    130,
  );

  // Note about estimation
  drawFooterNote(
    ctx,
    height,
    "⚠ ALF per-CTU estimation (full parsing pending)",
    295,
    {
      bottom: 26,
      boxH: 18,
      textBottom: 13,
      bg: "rgba(0,0,0,0.55)",
      color: "#ffdd88",
      font: "10px sans-serif",
    },
  );
}
