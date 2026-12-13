/**
 * AVS3 CCSAO (Cross-Component SAO) Overlay Renderer
 *
 * F9 (AVS3): Visualizes Cross-Component Sample Adaptive Offset per CTU.
 *
 * Color scheme:
 *   CCSAO applied   → cyan-blue tinted  rgba(0, 180, 220, 0.55)
 *   CCSAO not applied → grey            rgba(100, 100, 100, 0.25)
 *
 * luma_code (0..=4) modulates blue intensity for additional visual detail.
 *
 * ⚠ Data is a picture-level heuristic proxy until full AEC decoding is added.
 */

import type { OverlayRendererProps } from "../types";
import {
  drawCellGrid,
  drawFooterNote,
  drawGridLines,
  drawListLegend,
  drawNoDataNotice,
} from "../utils/drawing";

/** Map luma_code (0–4) to a cyan-to-blue gradient. */
function ccsaoColor(lumaCode: number): string {
  // luma_code 0 = deep blue, 4 = cyan
  const t = lumaCode / 4;
  const r = Math.round(0 + t * 0);
  const g = Math.round(100 + t * 80);
  const b = Math.round(220 - t * 20);
  return `rgba(${r},${g},${b},0.55)`;
}

export function Avs3CcsaoRenderer({
  ctx,
  width,
  height,
  frame,
}: OverlayRendererProps): void {
  const ccsaoMap = frame.ccsao_map;
  if (!ccsaoMap?.ccsao_applied?.length) {
    const msg = "CCSAO: disabled or unavailable";
    drawNoDataNotice(ctx, width, height, msg);
    return;
  }

  const { grid_w, grid_h, ctu_size, ccsao_applied, luma_code } = ccsaoMap;

  drawCellGrid(ctx, width, height, grid_w, grid_h, (_row, _col, idx) =>
    (ccsao_applied[idx] ?? false)
      ? ccsaoColor(luma_code[idx] ?? 0)
      : "rgba(100,100,100,0.22)",
  );

  // ── CTU grid lines ────────────────────────────────────────────────────────
  drawGridLines(ctx, width, height, grid_w, grid_h, "rgba(255,255,255,0.15)");

  // ── Legend ────────────────────────────────────────────────────────────────
  drawListLegend(
    ctx,
    [
      { color: ccsaoColor(2), label: "CCSAO applied" },
      {
        color: "rgba(100,100,100,0.60)",
        label: "not applied",
        textColor: "#aaaaaa",
      },
    ],
    { boxW: 130 },
  );

  // ── Proxy warning ─────────────────────────────────────────────────────────
  drawFooterNote(ctx, height, `⚠ CCSAO proxy — CTU=${ctu_size}px`, 140);
}
