/**
 * QPMapOverlay over fine grids (#1008): the AV1 QP grid has a cell per 4x4 pixels, so the
 * renderer paints one rectangle per run of equal QP along a row. These tests check that the
 * painted picture is still exactly one colour per cell: runs, missing cells, short grids,
 * the colour scale ends, and a metamorphic check against the same picture on a coarse grid.
 */
import { describe, it, expect } from "vitest";
import type { FrameInfo } from "@/types/video";
import { QPMapOverlay } from "@/components/panels/OverlayRenderer/renderers/QPMapRenderer";
import { qpToColor } from "@/components/panels/OverlayRenderer/utils/helpers";

interface Rect {
  fill: string;
  x: number;
  y: number;
  w: number;
  h: number;
}

/** A 2D context recording fillRect (with the fillStyle at that time) and fillText. */
function fakeCtx() {
  const rects: Rect[] = [];
  const texts: string[] = [];
  const state: Record<string, unknown> = {};
  const ctx = new Proxy(state, {
    get(target, prop: string) {
      if (prop === "fillRect") {
        return (x: number, y: number, w: number, h: number) => {
          rects.push({ fill: String(target.fillStyle), x, y, w, h });
        };
      }
      if (prop === "fillText") {
        return (t: string) => {
          texts.push(t);
        };
      }
      if (prop === "measureText") {
        return (t: string) => ({ width: t.length * 7 });
      }
      if (prop in target) return target[prop];
      return () => {};
    },
    set(target, prop: string, value) {
      target[prop] = value;
      return true;
    },
  }) as unknown as CanvasRenderingContext2D;
  return { ctx, rects, texts };
}

function grid(
  qp: number[],
  grid_w: number,
  grid_h: number,
  block = 4,
  range?: [number, number],
): NonNullable<FrameInfo["qp_grid"]> {
  const real = qp.filter((v) => v !== -1);
  return {
    grid_w,
    grid_h,
    block_w: block,
    block_h: block,
    qp,
    qp_min: range ? range[0] : Math.min(...real),
    qp_max: range ? range[1] : Math.max(...real),
  };
}

function render(qpGrid: NonNullable<FrameInfo["qp_grid"]>, width = 640) {
  const f = fakeCtx();
  QPMapOverlay({
    ctx: f.ctx,
    width,
    height: 360,
    frame: {
      frame_index: 0,
      frame_type: "I",
      size: 1,
      qp_grid: qpGrid,
    } as FrameInfo,
  });
  // The info badge's background is the last rectangle; the heatmap is everything before it.
  expect(f.rects.at(-1)?.fill).toBe("rgba(0, 0, 0, 0.7)");
  return { ...f, cells: f.rects.slice(0, -1) };
}

/** The colour every pixel of a `w` x `h` area is painted with (later rectangles win). */
function paint(rects: Rect[], w: number, h: number): (string | null)[] {
  const px: (string | null)[] = new Array<string | null>(w * h).fill(null);
  for (const r of rects) {
    for (let y = r.y; y < Math.min(h, r.y + r.h); y++) {
      for (let x = r.x; x < Math.min(w, r.x + r.w); x++) px[y * w + x] = r.fill;
    }
  }
  return px;
}

describe("QPMapOverlay on a 4x4-pixel grid (#1008)", () => {
  it("one rectangle per run of equal QP, each run as wide as its cells", () => {
    // 6x2 cells: row 0 = 2 2 5 5 5 9, row 1 = 9 9 9 9 9 9.
    const g = grid([2, 2, 5, 5, 5, 9, 9, 9, 9, 9, 9, 9], 6, 2);
    const { cells } = render(g);
    const heat = cells;
    expect(heat.map((r) => [r.x, r.y, r.w, r.h])).toEqual([
      [0, 0, 8, 4],
      [8, 0, 12, 4],
      [20, 0, 4, 4],
      [0, 4, 24, 4],
    ]);
    expect(heat.map((r) => r.fill)).toEqual([
      qpToColor(2, 2, 9),
      qpToColor(5, 2, 9),
      qpToColor(9, 2, 9),
      qpToColor(9, 2, 9),
    ]);
  });

  it("a run never crosses a row end, even with the same QP on both sides", () => {
    const { cells } = render(grid([7, 7, 7, 7], 2, 2, 4, [0, 10]));
    expect(cells.map((r) => [r.x, r.y, r.w])).toEqual([
      [0, 0, 8],
      [0, 4, 8],
    ]);
  });

  it("missing cells (-1) are not drawn and split the run around them", () => {
    const { cells } = render(grid([3, -1, 3, 3, -1, -1], 6, 1, 4, [3, 3]));
    expect(cells.map((r) => [r.x, r.w])).toEqual([
      [0, 4],
      [8, 8],
    ]);
  });

  it("a grid shorter than grid_w x grid_h leaves the rest unpainted, without NaN colours", () => {
    const { cells } = render(grid([4, 4, 4], 2, 2, 4, [0, 8]));
    expect(cells.map((r) => [r.x, r.y, r.w])).toEqual([
      [0, 0, 8],
      [0, 4, 4],
    ]);
    expect(cells.every((r) => !r.fill.includes("NaN"))).toBe(true);
  });

  it("the lowest and highest QP take the two ends of the colour scale", () => {
    const { cells } = render(grid([2, 26, 15], 3, 1));
    expect(cells.map((r) => r.fill)).toEqual([
      qpToColor(2, 2, 26),
      qpToColor(26, 2, 26),
      qpToColor(15, 2, 26),
    ]);
    expect(cells[0].fill).not.toBe(cells[1].fill);
  });

  it("paints the same picture as one cell per 4x4 pixels drawn one by one", () => {
    // Pseudo-random 12x9 grid with runs and holes.
    let x = 12345;
    const qp = Array.from({ length: 12 * 9 }, () => {
      x = (x * 1103515245 + 12345) & 0x7fffffff;
      const v = x % 7;
      return v === 6 ? -1 : 10 + (v >> 1);
    });
    const g = grid(qp, 12, 9);
    const { cells } = render(g);
    const reference: Rect[] = [];
    qp.forEach((v, i) => {
      if (v === -1) return;
      reference.push({
        fill: qpToColor(v, g.qp_min, g.qp_max),
        x: (i % 12) * 4,
        y: Math.floor(i / 12) * 4,
        w: 4,
        h: 4,
      });
    });
    expect(paint(cells, 48, 36)).toEqual(paint(reference, 48, 36));
    expect(cells.length).toBeLessThan(reference.length);
  });

  it("a block's 64x64 cell and its 256 4x4 cells paint the same pixels", () => {
    // Metamorphic: the old 64x64 grid of [26, 18 / 2, 2] and the same values per 4x4 cell.
    const coarse = render(grid([26, 18, 2, 2], 2, 2, 64));
    const fineQp: number[] = [];
    for (let row = 0; row < 32; row++) {
      for (let col = 0; col < 32; col++) {
        fineQp.push(row < 16 ? (col < 16 ? 26 : 18) : 2);
      }
    }
    const fine = render(grid(fineQp, 32, 32, 4));
    expect(paint(fine.cells, 128, 128)).toEqual(paint(coarse.cells, 128, 128));
    // 16 runs per row in the top half (two values), 1 in the bottom half.
    expect(fine.cells).toHaveLength(16 * 2 + 16);
  });

  it("a non-square cell steps rows by its height and runs by its width", () => {
    const g = { ...grid([1, 1, 2, 3, 3, 3], 3, 2), block_w: 16, block_h: 8 };
    const { cells, texts } = render(g);
    expect(cells.map((r) => [r.x, r.y, r.w, r.h])).toEqual([
      [0, 0, 32, 8],
      [32, 0, 16, 8],
      [0, 8, 48, 8],
    ]);
    expect(texts.slice(1)).toEqual(["Cells: 3x2", "Cell: 16x8 px"]);
  });

  it("the badge names the grid and its cell size", () => {
    const { texts } = render(grid(new Array<number>(48 * 32).fill(9), 48, 32));
    expect(texts).toEqual(["QP: 9 - 9", "Cells: 48x32", "Cell: 4x4 px"]);
  });

  // H.264 marks a cell with no QP with i16::MIN (its QP_Y can be -1, which is a real value).
  describe("a grid with its own missing marker (H.264)", () => {
    const MISSING = -32768;
    const avc = (qp: number[], grid_w: number, grid_h: number) => ({
      ...grid(qp, grid_w, grid_h, 16, [-1, 30]),
      missing: MISSING,
    });

    it("cells with the marker are not drawn; -1 is a real QP then", () => {
      const { cells } = render(avc([-1, MISSING, 30, MISSING], 4, 1));
      expect(cells.map((c) => c.x)).toEqual([0, 32]);
      expect(cells[0].fill).toBe(qpToColor(-1, -1, 30));
    });

    it("the badge counts the cells with no data", () => {
      const { texts } = render(avc([20, 21, MISSING, MISSING, MISSING], 5, 1));
      expect(texts).toEqual([
        "QP: -1 - 30",
        "Cells: 5x1",
        "Cell: 16x16 px",
        "No data: 3",
      ]);
    });

    it("a grid with no QP at all says no data and draws no cell", () => {
      const { cells, texts } = render(avc([MISSING, MISSING], 2, 1));
      expect(cells).toEqual([]);
      expect(texts[0]).toBe("QP: no data");
      expect(texts).not.toContain("No data: 2");
    });
  });
});
