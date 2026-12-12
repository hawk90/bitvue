/**
 * AV1 CDEF Filter Overlay Renderer
 *
 * F6 (AV1): over the picture, fills each filtered 8x8 block with the colour of the frame-header
 * strength set its 64x64 unit uses (`cdef_idx`), leaves skipped blocks (all four 4x4 units skip:
 * not filtered) clear, and dims the blocks of units that coded no set. A legend lists the sets.
 *
 * No direction arrows: the CDEF direction (spec 7.15.2) is computed by the decoder from the
 * reconstructed pixels before CDEF, which bitvue does not have; the arrows used to be drawn
 * from a placeholder 0 (#983).
 */

import type { FrameInfo } from "../../../../types/video";
import { drawNoDataNotice } from "../utils/drawing";
import type { Av1CdefData } from "../types";
import {
  CDEF_SET_COLORS,
  cdefBlockState,
  cdefBlockStatusNote,
  formatCdefSet,
} from "../../../../utils/av1Cdef";

/** Over the picture: a skipped block is left clear, a block of a unit without a set is dimmed. */
const DIM = "rgba(0, 0, 0, 0.6)";

interface Av1CdefRendererProps {
  ctx: CanvasRenderingContext2D;
  width: number;
  height: number;
  frame: FrameInfo;
  cdef: Av1CdefData | undefined;
}

/** Legend lines: damping, one per strength set (with its swatch colour), skip and unset. */
export function cdefLegendLines(
  cdef: Av1CdefData,
): { text: string; color: string | null }[] {
  const lines: { text: string; color: string | null }[] = [
    {
      text: `CDEF damping ${cdef.damping}, ${cdef.strengths.length} set(s)`,
      color: null,
    },
  ];
  cdef.strengths.forEach((set, i) =>
    lines.push({
      text: `Set ${i}: ${formatCdefSet(set)}`,
      color: CDEF_SET_COLORS[i & 7],
    }),
  );
  lines.push({ text: "Clear: skipped (not filtered)", color: null });
  lines.push({ text: "No set in 64x64 (not filtered)", color: DIM });
  const note = cdefBlockStatusNote(cdef.blockStatus);
  if (note) lines.push({ text: note, color: null });
  lines.push({ text: "Direction: not available", color: null });
  return lines;
}

export function Av1CdefRenderer({
  ctx,
  width,
  height,
  frame: _frame,
  cdef,
}: Av1CdefRendererProps): void {
  ctx.save();

  if (!cdef) {
    // Absent -- backend's extract_cdef_data returns None when the stream doesn't carry
    // cdef_params at all (distinct from a real block having strength 0), same "disabled"
    // convention as the sibling AV1-feature renderers.
    const msg = "CDEF: disabled";
    drawNoDataNotice(ctx, width, height, msg, {
      font: "14px monospace",
      boxH: 32,
      textDy: 21,
    });
    ctx.restore();
    return;
  }

  // Blocks: filtered ones in their set's colour, unset ones dimmed, skipped ones clear.
  ctx.lineWidth = 0.5;
  ctx.strokeStyle = "rgba(255, 255, 255, 0.30)";
  for (const block of cdef.blocks) {
    const state = cdefBlockState(block);
    if (state === "skip") continue;
    ctx.globalAlpha = state === "filtered" ? 0.6 : 1;
    ctx.fillStyle =
      state === "filtered" ? CDEF_SET_COLORS[block.cdefIdx & 7] : DIM;
    ctx.fillRect(block.x, block.y, block.size, block.size);
  }
  ctx.globalAlpha = 1;
  for (const block of cdef.blocks) {
    ctx.strokeRect(block.x, block.y, block.size, block.size);
  }

  // Legend box.
  const lines = cdefLegendLines(cdef);
  const lineH = 16;
  ctx.font = "11px monospace";
  const textW = Math.max(...lines.map((l) => ctx.measureText(l.text).width));
  const boxW = Math.ceil(textW) + 36;
  const boxH = 12 + lines.length * lineH;
  const boxX = 10;
  const boxY = Math.max(0, height - boxH - 10);
  ctx.fillStyle = "rgba(0, 0, 0, 0.72)";
  ctx.fillRect(boxX, boxY, boxW, boxH);
  lines.forEach((line, i) => {
    const y = boxY + 18 + i * lineH;
    let textX = boxX + 10;
    if (line.color) {
      ctx.fillStyle = line.color;
      ctx.fillRect(textX, y - 9, 10, 10);
      textX += 16;
    }
    ctx.fillStyle = "#ffffff";
    ctx.fillText(line.text, textX, y);
  });
  ctx.restore();
}
