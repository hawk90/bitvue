/**
 * Mode legend layout (#710): the old drawLegend gave every item a fixed 80px and anchored the box
 * bottom-right, so 4 items on a 320px video started at x = -30 (first swatch off the canvas) and
 * `NEARESTMV` ran into the next swatch. Labels are now measured, rows wrap, the box stays inside.
 */
import { describe, it, expect } from "vitest";
import {
  drawLegend,
  layoutLegend,
  type LegendLayout,
} from "@/components/panels/OverlayRenderer/utils/drawing";

/** 6px per character: a deterministic stand-in for ctx.measureText. */
const measure = (t: string) => t.length * 6;
const item = (label: string, color = "#123456") => ({ label, color });
const SWATCH_W = 16;
const LABEL_DX = 22; // swatch + gap

function labelRight(c: LegendLayout["cells"][number], scale = 1) {
  return c.x + (LABEL_DX + measure(c.label)) * scale;
}

/** Every swatch and label inside the box, the box inside the canvas, no two cells overlapping. */
function expectSane(l: LegendLayout, width: number, height: number) {
  const { box, cells, scale } = l;
  const eps = 1e-9;
  expect(box.x).toBeGreaterThanOrEqual(0);
  expect(box.y).toBeGreaterThanOrEqual(0);
  for (const c of cells) {
    expect(c.x).toBeGreaterThanOrEqual(box.x - eps);
    expect(labelRight(c, scale)).toBeLessThanOrEqual(box.x + box.width + eps);
    expect(c.y + 12 * scale).toBeLessThanOrEqual(box.y + box.height + eps);
  }
  if (box.width <= width) expect(box.x + box.width).toBeLessThanOrEqual(width);
  if (box.height <= height)
    expect(box.y + box.height).toBeLessThanOrEqual(height);
  const sameRow = (a: LegendLayout["cells"][number], b: typeof a) =>
    a.y === b.y;
  for (let i = 0; i < cells.length; i++)
    for (let j = i + 1; j < cells.length; j++)
      if (sameRow(cells[i], cells[j]))
        expect(labelRight(cells[i], scale)).toBeLessThan(cells[j].x);
}

describe("layoutLegend", () => {
  it("one item: a single row in the bottom-right corner, 10px from both edges", () => {
    const l = layoutLegend(measure, [item("8x8")], 320, 240);
    expect(l.cells).toHaveLength(1);
    expect(l.box.width).toBe(10 + LABEL_DX + 18 + 10);
    expect(l.box.x + l.box.width).toBe(310);
    expect(l.box.y + l.box.height).toBe(230);
    expectSane(l, 320, 240);
  });

  it("the #710 case: 4 prediction labels on a 320px video keep all swatches on the canvas", () => {
    const labels = ["NEWMV", "NEARESTMV", "NEARMV", "Compound"];
    const l = layoutLegend(
      measure,
      labels.map((s) => item(s)),
      320,
      240,
    );
    expect(l.cells.map((c) => c.label)).toEqual(labels);
    expect(Math.min(...l.cells.map((c) => c.x))).toBeGreaterThanOrEqual(0);
    expect(new Set(l.cells.map((c) => c.y)).size).toBeGreaterThan(1); // wrapped
    expectSane(l, 320, 240);
  });

  it("a long label pushes the next swatch right instead of overlapping it", () => {
    const l = layoutLegend(measure, [item("NEARESTMV"), item("X")], 1000, 500);
    expect(l.cells[1].y).toBe(l.cells[0].y);
    expect(l.cells[1].x).toBe(l.cells[0].x + LABEL_DX + 9 * 6 + 12);
    expectSane(l, 1000, 500);
  });

  it("many items wrap into as many rows as needed, in order", () => {
    const items = Array.from({ length: 20 }, (_, i) => item(`Mode${i}`));
    const l = layoutLegend(measure, items, 300, 400);
    expect(l.cells.map((c) => c.label)).toEqual(items.map((i) => i.label));
    const rows = [...new Set(l.cells.map((c) => c.y))];
    expect(rows.length).toBeGreaterThan(2);
    // reading order: a later cell is never on an earlier row
    for (let i = 1; i < l.cells.length; i++)
      expect(l.cells[i].y).toBeGreaterThanOrEqual(l.cells[i - 1].y);
    expectSane(l, 300, 400);
  });

  it("a wide canvas keeps everything on one row (no needless wrap)", () => {
    const items = ["8x8", "16x16", "32x32", "64x64"].map((s) => item(s));
    const l = layoutLegend(measure, items, 1920, 1080);
    expect(new Set(l.cells.map((c) => c.y)).size).toBe(1);
    expectSane(l, 1920, 1080);
  });

  it("a label longer than the canvas is cut with an ellipsis and stays inside", () => {
    const l = layoutLegend(measure, [item("A".repeat(200))], 160, 120);
    const c = l.cells[0];
    expect(c.label.endsWith("…")).toBe(true);
    expect(c.label.length).toBeLessThan(200);
    expect(l.box.x + l.box.width).toBeLessThanOrEqual(160);
    expectSane(l, 160, 120);
  });

  it("a canvas narrower than one swatch still starts the box at x >= 0", () => {
    const l = layoutLegend(measure, [item("NEWMV"), item("NEARMV")], 20, 20);
    expect(l.box.x).toBe(0);
    expect(l.box.y).toBe(0);
    for (const c of l.cells) expect(c.x).toBeGreaterThanOrEqual(0);
  });

  it("a normal canvas draws the legend at full size", () => {
    expect(layoutLegend(measure, [item("NEWMV")], 320, 240).scale).toBe(1);
  });

  // Legend taller than a tiny picture: 128x72 with the six F2 prediction labels wrapped one per
  // row was 113px tall, and the box was pinned at y = 0 and ran past the bottom.
  it("a 128x72 canvas shrinks the legend so the whole box fits", () => {
    const labels = ["DC", "SMOOTH", "NEWMV", "NEARESTMV", "NEARMV", "Compound"];
    const items = labels.map((s) => item(s));
    const l = layoutLegend(measure, items, 128, 72);
    expect(l.scale).toBeLessThan(1);
    expect(l.scale).toBeGreaterThanOrEqual(0.4);
    expect(l.box.y + l.box.height).toBeLessThanOrEqual(72);
    expect(l.box.x + l.box.width).toBeLessThanOrEqual(128);
    // every item kept, in order (a label may be cut with an ellipsis)
    l.cells.forEach((c, k) => {
      const kept = c.label.endsWith("…") ? c.label.slice(0, -1) : c.label;
      expect(labels[k].startsWith(kept)).toBe(true);
    });
    expectSane(l, 128, 72);
  });

  it("the shrink stops at 40%: a 20x20 canvas keeps a readable minimum", () => {
    const l = layoutLegend(
      measure,
      ["NEWMV", "NEARMV", "Compound"].map((s) => item(s)),
      20,
      20,
    );
    expect(l.scale).toBe(0.4);
  });

  it("metamorphic: a shorter canvas never gets a larger legend", () => {
    const items = ["DC", "SMOOTH", "NEWMV", "NEARESTMV", "NEARMV"].map((s) =>
      item(s),
    );
    let prev = Infinity;
    for (const h of [480, 240, 120, 90, 72, 48, 30]) {
      const l = layoutLegend(measure, items, 160, h);
      expect(l.scale).toBeLessThanOrEqual(prev);
      if (l.scale > 0.4) expect(l.box.y + l.box.height).toBeLessThanOrEqual(h);
      prev = l.scale;
    }
  });

  it("metamorphic: widening the canvas never adds rows", () => {
    const items = ["NEWMV", "NEARESTMV", "NEARMV", "Compound", "GLOBALMV"].map(
      (s) => item(s),
    );
    let prevRows = Infinity;
    for (const w of [120, 200, 320, 480, 640, 1280]) {
      const rows = new Set(
        layoutLegend(measure, items, w, 720).cells.map((c) => c.y),
      ).size;
      expect(rows).toBeLessThanOrEqual(prevRows);
      prevRows = rows;
    }
  });
});

describe("drawLegend", () => {
  function fakeCtx(charW = 6) {
    const rects: {
      x: number;
      y: number;
      w: number;
      h: number;
      fill: string;
    }[] = [];
    const texts: { text: string; x: number; y: number; fill: string }[] = [];
    const ctx = {
      fillStyle: "",
      font: "",
      measureText: (t: string) => ({ width: t.length * charW }),
      fillRect(x: number, y: number, w: number, h: number) {
        rects.push({ x, y, w, h, fill: ctx.fillStyle });
      },
      fillText(text: string, x: number, y: number) {
        texts.push({ text, x, y, fill: ctx.fillStyle });
      },
    };
    return { ctx: ctx as unknown as CanvasRenderingContext2D, rects, texts };
  }

  it("draws the box, then one swatch per item in its colour, labels after the swatch", () => {
    const { ctx, rects, texts } = fakeCtx();
    drawLegend(
      ctx,
      [item("NEWMV", "#ff0000"), item("NEARMV", "#00ff00")],
      320,
      240,
    );
    expect(rects).toHaveLength(3);
    expect(rects[0].fill).toBe("rgba(0, 0, 0, 0.7)");
    expect(rects[1]).toMatchObject({ w: SWATCH_W, h: 12, fill: "#ff0000" });
    expect(rects[2]).toMatchObject({ w: SWATCH_W, h: 12, fill: "#00ff00" });
    expect(texts.map((t) => t.text)).toEqual(["NEWMV", "NEARMV"]);
    expect(texts[0].x).toBe(rects[1].x + LABEL_DX);
    for (const r of rects) expect(r.x).toBeGreaterThanOrEqual(0);
  });

  it("uses the context's real text width: wider glyphs give a wider box", () => {
    const narrow = fakeCtx(5);
    const wide = fakeCtx(9);
    drawLegend(narrow.ctx, [item("Compound")], 640, 480);
    drawLegend(wide.ctx, [item("Compound")], 640, 480);
    expect(wide.rects[0].w - narrow.rects[0].w).toBe(8 * 4);
  });

  // #949: getCssVar used to return the NAME of an unset variable, so the label colour was the
  // string "--text-bright" (ignored by a real canvas). And --text-bright is #000 in the light
  // theme while the box is always near-black: the labels use the tooltip text token instead.
  it("labels fall back to white when the theme token is unset", () => {
    const { ctx, texts } = fakeCtx();
    drawLegend(ctx, [item("NEWMV")], 320, 240);
    expect(texts[0].fill).toBe("#fff");
  });

  it("labels stay light on the dark box in the light theme", () => {
    const root = document.documentElement.style;
    root.setProperty("--text-bright", "#000");
    root.setProperty("--text-tooltip", "rgb(255 255 255 / 90%)");
    try {
      const { ctx, texts } = fakeCtx();
      drawLegend(ctx, [item("NEWMV")], 320, 240);
      expect(texts[0].fill).toBe("rgb(255 255 255 / 90%)");
    } finally {
      root.removeProperty("--text-bright");
      root.removeProperty("--text-tooltip");
    }
  });

  it("a tiny canvas draws scaled swatches, font and label offsets", () => {
    const { ctx, rects, texts } = fakeCtx();
    const fonts: string[] = [];
    const realFillText = ctx.fillText.bind(ctx);
    ctx.fillText = (t: string, x: number, y: number) => {
      fonts.push(ctx.font);
      realFillText(t, x, y);
    };
    drawLegend(
      ctx,
      ["DC", "SMOOTH", "NEWMV", "NEARMV"].map((s) => item(s)),
      128,
      72,
    );
    const box = rects[0];
    expect(box.y + box.h).toBeLessThanOrEqual(72);
    const swatch = rects[1];
    expect(swatch.w).toBeLessThan(SWATCH_W);
    const scale = swatch.w / SWATCH_W;
    expect(swatch.h).toBeCloseTo(12 * scale, 10);
    expect(texts[0].x).toBeCloseTo(swatch.x + LABEL_DX * scale, 10);
    expect(texts[0].y).toBeCloseTo(swatch.y + 10 * scale, 10);
    expect(fonts[0]).toBe(`${11 * scale}px sans-serif`);
  });

  it("no items draws nothing", () => {
    const { ctx, rects, texts } = fakeCtx();
    drawLegend(ctx, [], 320, 240);
    expect(rects).toHaveLength(0);
    expect(texts).toHaveLength(0);
  });
});
