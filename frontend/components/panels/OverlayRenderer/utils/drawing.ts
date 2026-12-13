/**
 * Drawing Utilities for Overlay Rendering
 *
 * Canvas drawing functions for overlays
 */

import { getCssVar } from "../../../../utils/css";
import { resolveFrameTypeColor } from "../../../../utils/frameType";
import type { LegendItem } from "../types";

/**
 * Draw arrow between two points with proper offset from node edges
 */
export function drawArrowBetweenPoints(
  ctx: CanvasRenderingContext2D,
  x1: number,
  y1: number,
  x2: number,
  y2: number,
  nodeRadius: number,
  color: string,
): void {
  // Calculate direction and distance
  const dx = x2 - x1;
  const dy = y2 - y1;
  const distance = Math.sqrt(dx * dx + dy * dy);

  if (distance < nodeRadius * 2) return; // Too close

  // Calculate start and end points (at node edges)
  const startX = x1 + (dx / distance) * nodeRadius;
  const startY = y1 + (dy / distance) * nodeRadius;
  const endX = x2 - (dx / distance) * nodeRadius;
  const endY = y2 - (dy / distance) * nodeRadius;

  // Draw arrow line
  ctx.strokeStyle = color;
  ctx.lineWidth = 2;
  ctx.beginPath();
  ctx.moveTo(startX, startY);
  ctx.lineTo(endX, endY);
  ctx.stroke();

  // Draw arrowhead at end
  const angle = Math.atan2(endY - startY, endX - startX);
  const headLen = 8;

  ctx.fillStyle = color;
  ctx.beginPath();
  ctx.moveTo(endX, endY);
  ctx.lineTo(
    endX - headLen * Math.cos(angle - Math.PI / 6),
    endY - headLen * Math.sin(angle - Math.PI / 6),
  );
  ctx.lineTo(
    endX - headLen * Math.cos(angle + Math.PI / 6),
    endY - headLen * Math.sin(angle + Math.PI / 6),
  );
  ctx.closePath();
  ctx.fill();
}

/**
 * Draw an arrow from (x, y) with delta (dx, dy)
 */
export function drawArrow(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  dx: number,
  dy: number,
): void {
  const x2 = x + dx;
  const y2 = y + dy;

  // Draw line
  ctx.beginPath();
  ctx.moveTo(x, y);
  ctx.lineTo(x2, y2);
  ctx.stroke();

  // Draw arrowhead
  const angle = Math.atan2(dy, dx);
  const headLen = 6;
  ctx.beginPath();
  ctx.moveTo(x2, y2);
  ctx.lineTo(
    x2 - headLen * Math.cos(angle - Math.PI / 6),
    y2 - headLen * Math.sin(angle - Math.PI / 6),
  );
  ctx.lineTo(
    x2 - headLen * Math.cos(angle + Math.PI / 6),
    y2 - headLen * Math.sin(angle + Math.PI / 6),
  );
  ctx.closePath();
  ctx.fill();
}

/**
 * Draw frame type indicator in corner
 */
export function drawFrameTypeIndicator(
  ctx: CanvasRenderingContext2D,
  frameType: string,
  width: number,
): void {
  // A canvas cannot resolve `var(--frame-p)`: assigning it to fillStyle is ignored and the
  // letter was drawn in the box's own near-black (#707).
  const color = resolveFrameTypeColor(frameType);

  ctx.fillStyle = "rgba(0, 0, 0, 0.7)";
  ctx.fillRect(width - 60, 10, 50, 24);

  ctx.fillStyle = color;
  ctx.font = "bold 14px sans-serif";
  ctx.fillText(frameType, width - 50, 27);
}

const LEGEND_FONT_PX = 11;
const LEGEND_FONT = `${LEGEND_FONT_PX}px sans-serif`;
const LEGEND_MARGIN = 10; // gap between the legend box and the canvas edge
const LEGEND_PAD = 10; // inner padding of the box
const LEGEND_SWATCH_W = 16;
const LEGEND_SWATCH_H = 12;
const LEGEND_TEXT_GAP = 6; // swatch -> label
const LEGEND_ITEM_GAP = 12; // label -> next swatch
const LEGEND_ROW_H = 18;

export interface LegendCell {
  label: string;
  color: string;
  /** Swatch left edge; the label starts at `x + 22`. */
  x: number;
  /** Row top; the swatch spans `y .. y + 12`, the label baseline is `y + 10`. */
  y: number;
}

export interface LegendLayout {
  box: { x: number; y: number; width: number; height: number };
  cells: LegendCell[];
  /** Size factor for the font, swatches and gaps: 1, or less on a canvas too small for the
   *  legend at full size (see `layoutLegend`). Cell `x`/`y` are already in canvas pixels; the
   *  label starts at `x + 22 * scale`, its baseline is `y + 10 * scale`. */
  scale: number;
}

/** Smallest legend scale: below this the 11px labels (about 4px) are unreadable anyway. */
const LEGEND_MIN_SCALE = 0.4;
const LEGEND_SCALE_STEP = 0.05;

/**
 * Place legend items by their measured label widths (#710). Items flow left to right and wrap
 * when a row would get wider than the canvas; the box sits in the bottom-right corner and never
 * starts left of the canvas. A label too long for a row of its own is cut with an ellipsis.
 *
 * On a canvas too small for the box at full size (a 128x72 picture: one item per row, the box
 * taller than the picture) the whole legend is shrunk, down to `LEGEND_MIN_SCALE`: it is laid out
 * on a canvas `1 / scale` times larger, then every coordinate is multiplied by `scale`.
 */
export function layoutLegend(
  measure: (text: string) => number,
  items: LegendItem[],
  width: number,
  height: number,
): LegendLayout {
  // The shrink loop lays the same labels out several times: measure each text once.
  const widths = new Map<string, number>();
  const measureOnce = (text: string) => {
    let w = widths.get(text);
    if (w === undefined) {
      w = measure(text);
      widths.set(text, w);
    }
    return w;
  };
  for (let scale = 1; ; scale -= LEGEND_SCALE_STEP) {
    const s = Math.max(LEGEND_MIN_SCALE, scale);
    const w = width / s;
    const h = height / s;
    const l = layoutLegendAtFullSize(measureOnce, items, w, h);
    const fits = l.box.width <= w && l.box.height <= h;
    if (fits || s === LEGEND_MIN_SCALE) {
      if (s === 1) return l;
      return {
        box: {
          x: l.box.x * s,
          y: l.box.y * s,
          width: l.box.width * s,
          height: l.box.height * s,
        },
        cells: l.cells.map((c) => ({ ...c, x: c.x * s, y: c.y * s })),
        scale: s,
      };
    }
  }
}

function layoutLegendAtFullSize(
  measure: (text: string) => number,
  items: LegendItem[],
  width: number,
  height: number,
): LegendLayout {
  const swatchAndGap = LEGEND_SWATCH_W + LEGEND_TEXT_GAP;
  const maxRowW = Math.max(0, width - 2 * LEGEND_MARGIN - 2 * LEGEND_PAD);
  const maxLabelW = Math.max(0, maxRowW - swatchAndGap);

  const rows: { label: string; color: string; x: number }[][] = [[]];
  const rowW: number[] = [0];
  for (const item of items) {
    const { label, width: labelW } = fitLabel(measure, item.label, maxLabelW);
    const itemW = swatchAndGap + labelW;
    const r = rows.length - 1;
    const needed = rowW[r] === 0 ? itemW : rowW[r] + LEGEND_ITEM_GAP + itemW;
    if (rowW[r] > 0 && needed > maxRowW) {
      rows.push([{ label, color: item.color, x: 0 }]);
      rowW.push(itemW);
    } else {
      const x = rowW[r] === 0 ? 0 : rowW[r] + LEGEND_ITEM_GAP;
      rows[r].push({ label, color: item.color, x });
      rowW[r] = needed;
    }
  }

  const boxW = Math.max(...rowW) + 2 * LEGEND_PAD;
  const boxH =
    rows.length * LEGEND_ROW_H +
    2 * LEGEND_PAD -
    (LEGEND_ROW_H - LEGEND_SWATCH_H);
  const boxX = Math.max(0, width - boxW - LEGEND_MARGIN);
  const boxY = Math.max(0, height - boxH - LEGEND_MARGIN);
  const cells: LegendCell[] = [];
  rows.forEach((row, r) =>
    row.forEach((c) =>
      cells.push({
        label: c.label,
        color: c.color,
        x: boxX + LEGEND_PAD + c.x,
        y: boxY + LEGEND_PAD + r * LEGEND_ROW_H,
      }),
    ),
  );
  return {
    box: { x: boxX, y: boxY, width: boxW, height: boxH },
    cells,
    scale: 1,
  };
}

/** The label, or its longest prefix + ellipsis that fits `maxW`, with its measured width. */
function fitLabel(
  measure: (text: string) => number,
  label: string,
  maxW: number,
): { label: string; width: number } {
  const full = measure(label);
  if (full <= maxW) return { label, width: full };
  for (let n = label.length - 1; n > 0; n--) {
    const cut = label.slice(0, n) + "\u2026";
    const w = measure(cut);
    if (w <= maxW) return { label: cut, width: w };
  }
  return { label: "\u2026", width: measure("\u2026") };
}

/**
 * Draw legend for overlay (bottom-right; see `layoutLegend`).
 */
export function drawLegend(
  ctx: CanvasRenderingContext2D,
  items: LegendItem[],
  width: number,
  height: number,
): LegendLayout | null {
  if (items.length === 0) return null;
  ctx.font = LEGEND_FONT;
  const { box, cells, scale } = layoutLegend(
    (t) => ctx.measureText(t).width,
    items,
    width,
    height,
  );

  ctx.fillStyle = "rgba(0, 0, 0, 0.7)";
  ctx.fillRect(box.x, box.y, box.width, box.height);

  const textColor = getCssVar("--text-tooltip", "#fff");
  const font =
    scale === 1 ? LEGEND_FONT : `${LEGEND_FONT_PX * scale}px sans-serif`;
  for (const cell of cells) {
    ctx.fillStyle = cell.color;
    ctx.fillRect(
      cell.x,
      cell.y,
      LEGEND_SWATCH_W * scale,
      LEGEND_SWATCH_H * scale,
    );
    ctx.fillStyle = textColor;
    ctx.font = font;
    ctx.fillText(
      cell.label,
      cell.x + (LEGEND_SWATCH_W + LEGEND_TEXT_GAP) * scale,
      cell.y + 10 * scale,
    );
  }
  return { box, cells, scale };
}

type Rect = { x: number; y: number; width: number; height: number };

const BADGE_MARGIN = 10; // gap between the badge and the canvas's top-left corner
const BADGE_GAP = 2; // minimum gap between the badge and the legend box
// 6px text: the overlay canvas is the picture's own size, so a smaller font is a few blurred
// pixels on a tiny picture (checked on 136x72 at 0.27: unreadable) -- omit it instead.
const BADGE_MIN_SCALE = 0.5;

export interface BadgeLayout {
  x: number;
  y: number;
  width: number;
  height: number;
  /** Size factor for the badge's font and text offsets (1 = full size). */
  scale: number;
}

function intersects(a: Rect, b: Rect): boolean {
  return (
    a.x < b.x + b.width &&
    b.x < a.x + a.width &&
    a.y < b.y + b.height &&
    b.y < a.y + a.height
  );
}

/**
 * Top-left info badge ("Blocks: N / Modes: N") that never covers the legend (#961). At full size
 * when it clears the legend box; otherwise shrunk to fit the free strip above the legend or left
 * of it, whichever allows the larger badge. `null` (badge omitted) when neither leaves room for
 * at least `BADGE_MIN_SCALE` -- the legend is what reads the colours; the counts are also in the
 * Stats panel.
 */
export function layoutModeStatsBadge(
  baseW: number,
  baseH: number,
  legend: Rect | null,
  width: number,
): BadgeLayout | null {
  const full = {
    x: BADGE_MARGIN,
    y: BADGE_MARGIN,
    width: baseW,
    height: baseH,
  };
  if (!legend || !intersects(full, legend)) return { ...full, scale: 1 };
  const fitWidth = width / (BADGE_MARGIN + baseW);
  const above = Math.min(
    fitWidth,
    (legend.y - BADGE_GAP) / (BADGE_MARGIN + baseH),
  );
  const left = (legend.x - BADGE_GAP) / (BADGE_MARGIN + baseW);
  const scale = Math.min(1, Math.max(above, left));
  if (!(scale >= BADGE_MIN_SCALE)) return null;
  return {
    x: BADGE_MARGIN * scale,
    y: BADGE_MARGIN * scale,
    width: baseW * scale,
    height: baseH * scale,
    scale,
  };
}

/**
 * Draw the stats badge (`lines`, 12px monospace, 20px apart, dark box) in the top-left corner,
 * clear of `legend` (see `layoutModeStatsBadge`).
 */
export function drawModeStatsBadge(
  ctx: CanvasRenderingContext2D,
  lines: string[],
  legend: Rect | null,
  width: number,
  baseW = 160,
): void {
  const baseH = 10 + lines.length * 20;
  const badge = layoutModeStatsBadge(baseW, baseH, legend, width);
  if (!badge) return;
  const s = badge.scale;
  ctx.fillStyle = "rgba(0, 0, 0, 0.7)";
  ctx.fillRect(badge.x, badge.y, badge.width, badge.height);
  ctx.fillStyle = getCssVar("--text-tooltip", "#fff");
  ctx.font = `${12 * s}px monospace`;
  lines.forEach((line, i) =>
    ctx.fillText(line, badge.x + 10 * s, badge.y + (18 + i * 20) * s),
  );
}

export interface NoDataNoticeStyle {
  font?: string;
  boxH?: number;
  /** Baseline offset of the text from the box top. */
  textDy?: number;
  textColor?: string;
}

/**
 * Centered "no data" notice: translucent black box sized to the text, grey message.
 * Defaults match the codec renderers' 13px notice; the AV1 feature renderers pass a
 * 14px/32px variant. Does not save/restore the context (callers that need it do so).
 */
export function drawNoDataNotice(
  ctx: CanvasRenderingContext2D,
  width: number,
  height: number,
  msg: string,
  {
    font = "13px monospace",
    boxH = 30,
    textDy = 20,
    textColor = "#888888",
  }: NoDataNoticeStyle = {},
): void {
  ctx.font = font;
  const boxW = ctx.measureText(msg).width + 24;
  const boxX = (width - boxW) / 2;
  const boxY = (height - boxH) / 2;
  ctx.fillStyle = "rgba(0,0,0,0.70)";
  ctx.fillRect(boxX, boxY, boxW, boxH);
  ctx.fillStyle = textColor;
  ctx.fillText(msg, boxX + 12, boxY + textDy);
}

/**
 * Fill a cols x rows grid of equal cells spanning width x height. `colorAt` returns the fill
 * colour for a cell, or null to leave the cell untouched (fillStyle is not set for it).
 */
export function drawCellGrid(
  ctx: CanvasRenderingContext2D,
  width: number,
  height: number,
  cols: number,
  rows: number,
  colorAt: (row: number, col: number, idx: number) => string | null,
): void {
  const cellW = width / cols;
  const cellH = height / rows;
  for (let row = 0; row < rows; row++) {
    for (let col = 0; col < cols; col++) {
      const color = colorAt(row, col, row * cols + col);
      if (color === null) continue;
      ctx.fillStyle = color;
      ctx.fillRect(col * cellW, row * cellH, cellW, cellH);
    }
  }
}

/** Hairlines on every cell boundary of a cols x rows grid (cols+1 vertical, rows+1 horizontal). */
export function drawGridLines(
  ctx: CanvasRenderingContext2D,
  width: number,
  height: number,
  cols: number,
  rows: number,
  strokeStyle: string,
): void {
  const cellW = width / cols;
  const cellH = height / rows;
  ctx.strokeStyle = strokeStyle;
  ctx.lineWidth = 0.5;
  for (let col = 0; col <= cols; col++) {
    ctx.beginPath();
    ctx.moveTo(col * cellW, 0);
    ctx.lineTo(col * cellW, height);
    ctx.stroke();
  }
  for (let row = 0; row <= rows; row++) {
    ctx.beginPath();
    ctx.moveTo(0, row * cellH);
    ctx.lineTo(width, row * cellH);
    ctx.stroke();
  }
}

/**
 * A filled box with one line of text: box fill, box, text colour, font (skipped when `font` is
 * omitted: the context's current font is used), text.
 */
export function drawTextBox(
  ctx: CanvasRenderingContext2D,
  text: string,
  box: Rect,
  textX: number,
  textY: number,
  style: { bg: string; color: string; font?: string },
): void {
  ctx.fillStyle = style.bg;
  ctx.fillRect(box.x, box.y, box.width, box.height);
  ctx.fillStyle = style.color;
  if (style.font !== undefined) ctx.font = style.font;
  ctx.fillText(text, textX, textY);
}

/**
 * Top-left "data not available" box: 30px high at (10, 10), 12px sans-serif text at (20, 30).
 * The box width is the caller's (each renderer sized it for its own message).
 */
export function drawCornerNotice(
  ctx: CanvasRenderingContext2D,
  msg: string,
  boxW: number,
  {
    bg = "rgba(0,0,0,0.7)",
    color = "#fff",
  }: { bg?: string; color?: string } = {},
): void {
  drawTextBox(ctx, msg, { x: 10, y: 10, width: boxW, height: 30 }, 20, 30, {
    bg,
    color,
    font: "12px sans-serif",
  });
}

export interface FooterNoteStyle {
  /** Box top, measured up from the canvas bottom. */
  bottom?: number;
  boxH?: number;
  /** Text baseline, measured up from the canvas bottom. */
  textBottom?: number;
  bg?: string;
  color?: string;
  /** `null`: leave the context's font as it is. */
  font?: string | null;
}

/**
 * Bottom-left one-line note ("proxy" caveats): box at x 10, text at x 14. Defaults are the
 * AVS3 / JPEG XS / VC-3 footer (16px box 22px up, 9px light-blue text).
 */
export function drawFooterNote(
  ctx: CanvasRenderingContext2D,
  height: number,
  msg: string,
  boxW: number,
  {
    bottom = 22,
    boxH = 16,
    textBottom = 9,
    bg = "rgba(0,0,0,0.60)",
    color = "#aaddff",
    font = "9px sans-serif",
  }: FooterNoteStyle = {},
): void {
  drawTextBox(
    ctx,
    msg,
    { x: 10, y: height - bottom, width: boxW, height: boxH },
    14,
    height - textBottom,
    { bg, color, font: font ?? undefined },
  );
}

export interface ListLegendItem extends LegendItem {
  /** Label colour for this row (default: the legend's `textColor`). */
  textColor?: string;
}

export interface ListLegendStyle {
  /** Box width; fixed per renderer, not measured. */
  boxW: number;
  x?: number;
  y?: number;
  padX?: number;
  padY?: number;
  swatch?: number;
  /** Row pitch. */
  itemH?: number;
  /** Gap between the swatch and the label. */
  textGap?: number;
  /** Label baseline below the row top. */
  textDy?: number;
  bg?: string;
  font?: string;
  textColor?: string;
}

/**
 * Top-left legend box with one swatch + label per row, box height = 2 * padY + rows * itemH.
 * Unlike `drawLegend` (bottom-right, measured, wrapping) the layout is fixed: this is the legend
 * the codec renderers draw. Defaults are the 10px-sans-serif / 10px-swatch / 16px-row variant.
 */
export function drawListLegend(
  ctx: CanvasRenderingContext2D,
  items: ListLegendItem[],
  {
    boxW,
    x = 10,
    y = 10,
    padX = 8,
    padY = 8,
    swatch = 10,
    itemH = 16,
    textGap = 5,
    textDy = 9,
    bg = "rgba(0,0,0,0.68)",
    font = "10px sans-serif",
    textColor = "#ffffff",
  }: ListLegendStyle,
): void {
  ctx.fillStyle = bg;
  ctx.fillRect(x, y, boxW, padY * 2 + items.length * itemH);
  ctx.font = font;
  items.forEach((item, i) => {
    const rowY = y + padY + i * itemH;
    ctx.fillStyle = item.color;
    ctx.fillRect(x + padX, rowY, swatch, swatch);
    ctx.fillStyle = item.textColor ?? textColor;
    ctx.fillText(item.label, x + padX + swatch + textGap, rowY + textDy);
  });
}

/**
 * Legend as one row of unboxed 10px swatches (each on a dark backing square) with white labels,
 * starting at (x, y), one item every `step` px.
 */
export function drawSwatchRow(
  ctx: CanvasRenderingContext2D,
  items: LegendItem[],
  step: number,
  { x = 10, y = 12 }: { x?: number; y?: number } = {},
): void {
  ctx.font = "11px sans-serif";
  let lx = x;
  for (const item of items) {
    ctx.fillStyle = "rgba(0,0,0,0.6)";
    ctx.fillRect(lx, y, 10, 10);
    ctx.fillStyle = item.color;
    ctx.fillRect(lx, y, 10, 10);
    ctx.fillStyle = "#fff";
    ctx.fillText(item.label, lx + 14, y + 9);
    lx += step;
  }
}

// Re-export getFrameTypeColor from colors for convenience
import { getFrameTypeColor as getFrameTypeColorFromColors } from "./colors";
export { getFrameTypeColorFromColors as getFrameTypeColor };
