/**
 * H.265 / H.266 Prediction Mode Overlay Renderer ("PU Type")
 *
 * Info overlay: colors each cell of the frame's reference index grid (a minimum coding block)
 * by the CuPredMode of the coding unit holding it -- MODE_INTRA, MODE_INTER or MODE_SKIP, and for
 * H.266 also MODE_IBC and MODE_PLT (palette), as the CTU walk read it (`ref_idx_grid.pred_mode`). A cell the walk did not read (`null`) is not
 * drawn -- no data, never a default mode. Merge is not told apart from other inter prediction
 * units here: the syntax tree lists merge_idx per prediction unit.
 */

import type { OverlayRendererProps } from "../types";
import { drawListLegend } from "../utils/drawing";

const PRED_MODE_COLORS: Record<number, string> = {
  0: "rgba(234, 67, 53,0.55)", // MODE_INTRA
  1: "rgba( 66,135,245,0.55)", // MODE_INTER
  2: "rgba( 52,168, 83,0.55)", // MODE_SKIP
  3: "rgba(171, 71,188,0.55)", // MODE_IBC (H.266)
  4: "rgba(251,188,  5,0.55)", // MODE_PLT (H.266)
};

const PRED_MODE_LABELS: Record<number, string> = {
  0: "Intra",
  1: "Inter",
  2: "Skip",
  3: "IBC",
  4: "Palette",
};

export function HevcPuTypeOverlay({
  ctx,
  width,
  height,
  frame,
}: OverlayRendererProps): void {
  const grid = frame.ref_idx_grid;
  const modes = grid?.pred_mode;
  if (!grid || !modes || modes.length === 0) return;

  const { grid_w, grid_h, block_w, block_h } = grid;
  const scaleX = width / (grid_w * block_w);
  const scaleY = height / (grid_h * block_h);
  const bw = block_w * scaleX;
  const bh = block_h * scaleY;

  const present = new Set<number>();
  for (let row = 0; row < grid_h; row++) {
    for (let col = 0; col < grid_w; col++) {
      const mode = modes[row * grid_w + col];
      if (mode == null) continue;
      const color = PRED_MODE_COLORS[mode];
      if (!color) continue;
      ctx.fillStyle = color;
      ctx.fillRect(col * bw, row * bh, bw, bh);
      present.add(mode);
    }
  }

  const legendItems = Array.from(present)
    .sort((a, b) => a - b)
    .map((m) => ({
      color: (PRED_MODE_COLORS[m] ?? "").replace(/[\d.]+\)$/, "0.85)"),
      label: PRED_MODE_LABELS[m] ?? `Mode ${m}`,
    }));
  if (legendItems.length === 0) return;
  drawListLegend(ctx, legendItems, {
    boxW: 80,
    padY: 6,
    bg: "rgba(0,0,0,0.70)",
  });
}
