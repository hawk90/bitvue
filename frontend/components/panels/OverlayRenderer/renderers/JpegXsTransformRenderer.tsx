/**
 * JPEG XS Transform Overlay Renderer
 *
 * F3 (JPEG XS): Wavelet decomposition tree visualisation.
 * Renders the quadtree partition of the frame into wavelet sub-bands,
 * colour-coded by decomposition level (finest→coarsest).
 */

import type { OverlayRendererProps } from "../types";
import {
  drawListLegend,
  drawNoDataNotice,
  type ListLegendItem,
} from "../utils/drawing";

/** Level colours: deepest (finest detail) → brightest */
const LEVEL_COLORS = [
  "rgba(220, 80,  80, 0.65)", // level 0 — finest HH
  "rgba(220,160,  40, 0.65)", // level 1
  "rgba(100,200,  80, 0.65)", // level 2
  "rgba( 40,160, 220, 0.65)", // level 3
  "rgba(160, 60, 220, 0.65)", // level 4 (coarsest non-LL)
];

const LL_COLOR = "rgba(255,255,255,0.25)";

export function JpegXsTransformRenderer({
  ctx,
  width,
  height,
  frame,
}: OverlayRendererProps): void {
  const map = frame.transform_map;

  if (!map?.nodes?.length) {
    const msg = "Transform: no decomp data";
    drawNoDataNotice(ctx, width, height, msg);
    return;
  }

  const { nodes, decomp_h } = map;

  for (const node of nodes) {
    const px = node.x * width;
    const py = node.y * height;
    const pw = node.w * width;
    const ph = node.h * height;

    const color =
      node.name === "LL"
        ? LL_COLOR
        : (LEVEL_COLORS[node.level] ?? LEVEL_COLORS[LEVEL_COLORS.length - 1]);

    ctx.fillStyle = color;
    ctx.fillRect(px, py, pw, ph);

    // Border
    ctx.strokeStyle = "rgba(255,255,255,0.30)";
    ctx.lineWidth = 0.5;
    ctx.strokeRect(px, py, pw, ph);

    // Label
    if (pw > 24 && ph > 12) {
      ctx.fillStyle = "rgba(255,255,255,0.90)";
      ctx.font = `${Math.min(12, ph * 0.35)}px monospace`;
      ctx.fillText(node.name, px + 4, py + ph * 0.6);
    }
  }

  // ── Legend ─────────────────────────────────────────────────────────────────
  const levels = Math.min(decomp_h, LEVEL_COLORS.length);
  const legendItems: ListLegendItem[] = [
    { color: LL_COLOR, label: "LL (coarse)" },
  ];
  for (let l = 0; l < levels; l++) {
    legendItems.push({ color: LEVEL_COLORS[l], label: `Level ${l + 1}` });
  }
  drawListLegend(ctx, legendItems, { boxW: 110, textGap: 4 });
}
