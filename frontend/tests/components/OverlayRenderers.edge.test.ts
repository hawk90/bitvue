/**
 * Edge cases of the AV1 block-type, AVC MB-type / ref-idx and VVC dual-tree / ALF / LMCS overlay
 * renderers (components/panels/OverlayRenderer/renderers/): no data, empty grids, a 0x0 canvas,
 * unknown and missing values, legend contents, and a metamorphic check (doubling the canvas
 * doubles every block rectangle).
 */
import { describe, it, expect } from "vitest";
import type { FrameInfo } from "@/types/video";
import { Av1BlockTypeOverlay } from "@/components/panels/OverlayRenderer/renderers/Av1BlockTypeRenderer";
import { AvcMbTypeOverlay } from "@/components/panels/OverlayRenderer/renderers/AvcMbTypeRenderer";
import { AvcRefIdxOverlay } from "@/components/panels/OverlayRenderer/renderers/AvcRefIdxRenderer";
import { HevcPuTypeOverlay } from "@/components/panels/OverlayRenderer/renderers/HevcPuTypeRenderer";
import { VvcAdaptiveFilterRenderer } from "@/components/panels/OverlayRenderer/renderers/VvcAdaptiveFilterRenderer";
import { VvcDualTreeRenderer } from "@/components/panels/OverlayRenderer/renderers/VvcDualTreeRenderer";
import { VvcInverseMapRenderer } from "@/components/panels/OverlayRenderer/renderers/VvcInverseMapRenderer";
import type { OverlayRendererProps } from "@/components/panels/OverlayRenderer/types";

interface Rect {
  fill: string;
  x: number;
  y: number;
  w: number;
  h: number;
}

/** A 2D context that records fillRect (with the fillStyle at that time) and fillText. */
function fakeCtx() {
  const rects: Rect[] = [];
  const texts: string[] = [];
  let calls = 0;
  const state: Record<string, unknown> = {};
  const ctx = new Proxy(state, {
    get(target, prop: string) {
      if (prop === "fillRect") {
        return (x: number, y: number, w: number, h: number) => {
          calls++;
          rects.push({
            fill: String(target.fillStyle).replace(/\s+/g, ""),
            x,
            y,
            w,
            h,
          });
        };
      }
      if (prop === "fillText") {
        return (t: string) => {
          calls++;
          texts.push(t);
        };
      }
      if (prop === "createLinearGradient") {
        return () => ({ addColorStop: () => {} });
      }
      if (prop in target) return target[prop];
      return () => {
        calls++;
      };
    },
    set(target, prop: string, value) {
      target[prop] = value;
      return true;
    },
  }) as unknown as CanvasRenderingContext2D;
  return { ctx, rects, texts, calls: () => calls };
}

const frameWith = (extra: Partial<FrameInfo>): FrameInfo =>
  ({ frame_index: 0, frame_type: "P", size: 1, ...extra }) as FrameInfo;

function run(
  renderer: (p: OverlayRendererProps) => void,
  frame: FrameInfo,
  width = 64,
  height = 32,
) {
  const f = fakeCtx();
  renderer({ ctx: f.ctx, width, height, frame });
  return f;
}

function mvGrid(mode: number[], grid_w: number, grid_h: number) {
  return {
    coded_width: grid_w * 8,
    coded_height: grid_h * 8,
    block_w: 8,
    block_h: 8,
    grid_w,
    grid_h,
    mv_l0: [],
    mv_l1: [],
    mode,
  } as unknown as FrameInfo["mv_grid"];
}

describe("Av1BlockTypeOverlay", () => {
  it("draws nothing without an mv grid or without modes", () => {
    expect(run(Av1BlockTypeOverlay, frameWith({})).calls()).toBe(0);
    const noMode = mvGrid([], 1, 1)!;
    delete (noMode as { mode?: unknown }).mode;
    expect(
      run(Av1BlockTypeOverlay, frameWith({ mv_grid: noMode })).calls(),
    ).toBe(0);
  });

  it("a 0x0 grid draws only the 5-item legend", () => {
    const f = run(
      Av1BlockTypeOverlay,
      frameWith({ mv_grid: mvGrid([], 0, 0) }),
    );
    expect(f.texts).toEqual(["INTRA", "INTER", "SKIP", "INTRA_BC", "COMPOUND"]);
    expect(f.rects).toHaveLength(1 + 5);
  });

  it("maps each BlockMode to its colour; None, unknown and missing cells are grey", () => {
    // 0=None 1=Inter 2=Intra 3=Skip 4=IntraBc 5=Compound 9=unknown, last cell missing
    const f = run(
      Av1BlockTypeOverlay,
      frameWith({ mv_grid: mvGrid([0, 1, 2, 3, 4, 5, 9], 8, 1) }),
      64,
      8,
    );
    const cells = f.rects.slice(0, 8).map((r) => r.fill);
    const grey = "rgba(128,128,128,0.30)";
    expect(cells[0]).toBe(grey);
    expect(cells[1]).toBe("rgba(52,168,83,0.45)");
    expect(cells[2]).toBe("rgba(66,135,245,0.48)");
    expect(cells[3]).toBe("rgba(251,188,5,0.48)");
    expect(cells[4]).toBe("rgba(153,0,255,0.48)");
    expect(cells[5]).toBe("rgba(255,140,0,0.48)");
    expect(cells[6]).toBe(grey);
    expect(cells[7]).toBe(grey);
  });

  it("a 0x0 canvas draws zero-size cells, no NaN", () => {
    const f = run(
      Av1BlockTypeOverlay,
      frameWith({ mv_grid: mvGrid([1, 2, 3, 1], 2, 2) }),
      0,
      0,
    );
    const cells = f.rects.slice(0, 4);
    for (const r of cells) {
      expect([r.x, r.y, r.w, r.h]).toEqual([0, 0, 0, 0]);
    }
  });

  it("metamorphic: doubling the canvas doubles every cell", () => {
    const frame = frameWith({ mv_grid: mvGrid([1, 2, 3, 4, 5, 1], 3, 2) });
    const a = run(Av1BlockTypeOverlay, frame, 60, 20).rects.slice(0, 6);
    const b = run(Av1BlockTypeOverlay, frame, 120, 40).rects.slice(0, 6);
    b.forEach((r, i) => {
      expect([r.x, r.y, r.w, r.h]).toEqual([
        a[i].x * 2,
        a[i].y * 2,
        a[i].w * 2,
        a[i].h * 2,
      ]);
      expect(r.fill).toBe(a[i].fill);
    });
  });
});

function mbGrid(mb_types: (number | null)[], grid_w: number, grid_h: number) {
  return {
    coded_width: grid_w * 16,
    coded_height: grid_h * 16,
    block_w: 16,
    block_h: 16,
    grid_w,
    grid_h,
    mb_types,
  };
}

describe("AvcMbTypeOverlay", () => {
  it("draws nothing without a grid or with an empty type list", () => {
    expect(run(AvcMbTypeOverlay, frameWith({})).calls()).toBe(0);
    expect(
      run(
        AvcMbTypeOverlay,
        frameWith({ mb_type_grid: mbGrid([], 2, 2) }),
      ).calls(),
    ).toBe(0);
  });

  it("all-null types draw no cell and no legend", () => {
    const f = run(
      AvcMbTypeOverlay,
      frameWith({ mb_type_grid: mbGrid([null, null], 2, 1) }),
    );
    expect(f.calls()).toBe(0);
  });

  it("the legend lists only the types present, sorted, unknown ones as 'Type N'", () => {
    const f = run(
      AvcMbTypeOverlay,
      frameWith({ mb_type_grid: mbGrid([10, 0, null, 99, 0, 11], 3, 2) }),
    );
    expect(f.texts).toEqual(["I4×4", "P-Skip", "B-Skip", "Type 99"]);
    const cells = f.rects.slice(0, 5).map((r) => r.fill);
    expect(cells[2]).toBe("rgba(128,128,128,0.40)"); // type 99
  });

  it("a grid larger than the type list leaves the missing cells undrawn", () => {
    const f = run(
      AvcMbTypeOverlay,
      frameWith({ mb_type_grid: mbGrid([1], 4, 4) }),
    );
    // one cell + legend box + one swatch
    expect(f.rects).toHaveLength(3);
  });

  it("a 0x0 canvas draws zero-size cells", () => {
    const f = run(
      AvcMbTypeOverlay,
      frameWith({ mb_type_grid: mbGrid([1, 2], 2, 1) }),
      0,
      0,
    );
    expect(f.rects.slice(0, 2).every((r) => r.w === 0 && r.h === 0)).toBe(true);
  });
});

function refGrid(
  ref_idx_l0: (number | null)[],
  grid_w: number,
  grid_h: number,
) {
  return {
    coded_width: grid_w * 16,
    coded_height: grid_h * 16,
    block_w: 16,
    block_h: 16,
    grid_w,
    grid_h,
    ref_idx_l0,
    ref_idx_l1: [],
  };
}

describe("AvcRefIdxOverlay", () => {
  it("draws nothing without a grid or with an empty L0 list", () => {
    expect(run(AvcRefIdxOverlay, frameWith({})).calls()).toBe(0);
    expect(
      run(
        AvcRefIdxOverlay,
        frameWith({ ref_idx_grid: refGrid([], 1, 1) }),
      ).calls(),
    ).toBe(0);
  });

  it("no-L0 first in the legend, then refs ascending; refs past 7 wrap the palette", () => {
    const f = run(
      AvcRefIdxOverlay,
      frameWith({
        ref_idx_grid: refGrid([9, null, 0, 1], 4, 1),
        mb_type_grid: mbGrid([3, 0, 3, 3], 4, 1),
      }),
    );
    expect(f.texts).toEqual([
      "No L0 ref",
      "Ref L0[0]",
      "Ref L0[1]",
      "Ref L0[9]",
    ]);
    const cells = f.rects.slice(0, 4).map((r) => r.fill);
    expect(cells[0]).toBe(cells[3]); // 9 % 8 == 1
    expect(cells[1]).toBe("rgba(60,60,60,0.50)");
  });

  it("a read macroblock beyond the L0 list has no L0 index", () => {
    const f = run(
      AvcRefIdxOverlay,
      frameWith({
        ref_idx_grid: refGrid([0], 2, 1),
        mb_type_grid: mbGrid([3, 0], 2, 1),
      }),
    );
    expect(f.rects[1].fill).toBe("rgba(60,60,60,0.50)");
    expect(f.texts).toEqual(["No L0 ref", "Ref L0[0]"]);
  });

  // A macroblock the analysis did not read has neither a type nor a ref_idx: no data, not intra.
  it("an unread macroblock (no MB type) is not drawn, never as intra", () => {
    const f = run(
      AvcRefIdxOverlay,
      frameWith({
        ref_idx_grid: refGrid([0, null, null], 3, 1),
        mb_type_grid: mbGrid([3, 0, null], 3, 1),
      }),
      48,
      16,
    );
    const cells = f.rects.filter((r) => r.w === 16 && r.h === 16);
    expect(cells.map((r) => r.x)).toEqual([0, 16]);
    expect(f.texts).toEqual(["No L0 ref", "Ref L0[0]"]);
  });

  it("without an MB type grid no null cell is drawn", () => {
    const f = run(
      AvcRefIdxOverlay,
      frameWith({ ref_idx_grid: refGrid([null, 1], 2, 1) }),
      32,
      16,
    );
    const cells = f.rects.filter((r) => r.w === 16 && r.h === 16);
    expect(cells.map((r) => r.x)).toEqual([16]);
    expect(f.texts).toEqual(["Ref L0[1]"]);
  });

  it("a frame with no macroblock read draws nothing", () => {
    const f = run(
      AvcRefIdxOverlay,
      frameWith({
        ref_idx_grid: refGrid([null, null], 2, 1),
        mb_type_grid: mbGrid([null, null], 2, 1),
      }),
    );
    expect(f.calls()).toBe(0);
  });
});

/** An H.265 reference index grid: 8x8 cells with the walk's CuPredMode per cell. */
function hevcRefGrid(
  ref_idx_l0: (number | null)[],
  pred_mode: (number | null)[],
  grid_w: number,
  grid_h: number,
) {
  return {
    ...refGrid(ref_idx_l0, grid_w, grid_h),
    coded_width: grid_w * 8,
    coded_height: grid_h * 8,
    block_w: 8,
    block_h: 8,
    pred_mode,
  };
}

// H.265: the grid's own pred_mode says which cells were read. An intra / skipped / merged cell
// (null index, a mode) is "No L0 ref"; an unread cell (null mode) is not drawn.
describe("AvcRefIdxOverlay with an H.265 grid", () => {
  it("draws read cells only, by the grid's pred_mode", () => {
    const f = run(
      AvcRefIdxOverlay,
      frameWith({
        ref_idx_grid: hevcRefGrid([0, null, null, 1], [1, 0, null, 1], 4, 1),
      }),
      32,
      8,
    );
    const cells = f.rects.filter((r) => r.w === 8 && r.h === 8);
    expect(cells.map((r) => r.x)).toEqual([0, 8, 24]);
    expect(cells[1].fill).toBe("rgba(60,60,60,0.50)");
    expect(f.texts).toEqual(["No L0 ref", "Ref L0[0]", "Ref L0[1]"]);
  });

  it("a picture with no coding unit read draws nothing", () => {
    const f = run(
      AvcRefIdxOverlay,
      frameWith({
        ref_idx_grid: hevcRefGrid([null, null], [null, null], 2, 1),
      }),
    );
    expect(f.calls()).toBe(0);
  });
});

describe("HevcPuTypeOverlay", () => {
  it("draws nothing without a grid or without prediction modes (H.264)", () => {
    expect(run(HevcPuTypeOverlay, frameWith({})).calls()).toBe(0);
    expect(
      run(
        HevcPuTypeOverlay,
        frameWith({ ref_idx_grid: refGrid([0, 1], 2, 1) }),
      ).calls(),
    ).toBe(0);
  });

  it("colours intra / inter / skip cells, leaves unread cells out, legend in mode order", () => {
    const f = run(
      HevcPuTypeOverlay,
      frameWith({
        ref_idx_grid: hevcRefGrid([null, 0, null, null], [2, 1, null, 0], 4, 1),
      }),
      32,
      8,
    );
    const cells = f.rects.filter((r) => r.w === 8 && r.h === 8);
    expect(cells.map((r) => r.x)).toEqual([0, 8, 24]);
    expect(new Set(cells.map((r) => r.fill)).size).toBe(3);
    expect(f.texts).toEqual(["Intra", "Inter", "Skip"]);
  });

  it("a picture with no coding unit read draws nothing", () => {
    const f = run(
      HevcPuTypeOverlay,
      frameWith({ ref_idx_grid: hevcRefGrid([null], [null], 1, 1) }),
    );
    expect(f.calls()).toBe(0);
  });
});

function qpGrid(qp: number[], grid_w: number, grid_h: number) {
  return {
    grid_w,
    grid_h,
    block_w: 64,
    block_h: 64,
    qp,
    qp_min: Math.min(...qp, 0),
    qp_max: Math.max(...qp, 0),
  };
}

describe("VvcAdaptiveFilterRenderer", () => {
  it("without a QP grid it says so", () => {
    const f = run(VvcAdaptiveFilterRenderer, frameWith({}));
    expect(f.texts).toEqual([
      "ALF data requires QP grid — not available for this frame",
    ]);
  });

  it("an empty grid draws no cell, only the legend and the estimate note", () => {
    const f = run(
      VvcAdaptiveFilterRenderer,
      frameWith({ qp_grid: qpGrid([], 0, 0) }),
    );
    expect(f.texts).toEqual([
      "ALF applied (est.)",
      "No ALF",
      "⚠ ALF per-CTU estimation (full parsing pending)",
    ]);
  });

  it("uniform QP: every CTU at the average counts as ALF applied", () => {
    const f = run(
      VvcAdaptiveFilterRenderer,
      frameWith({ qp_grid: qpGrid([30, 30, 30, 30], 2, 2) }),
    );
    const cells = f.rects.slice(0, 4).map((r) => r.fill);
    expect(new Set(cells)).toEqual(new Set(["rgba(68,136,255,0.40)"]));
  });

  it("below-average QP is applied, above-average is not", () => {
    const f = run(
      VvcAdaptiveFilterRenderer,
      frameWith({ qp_grid: qpGrid([20, 40], 2, 1) }),
    );
    expect(f.rects[0].fill).toBe("rgba(68,136,255,0.40)");
    expect(f.rects[1].fill).toBe("rgba(136,136,136,0.15)");
  });

  it("a 0x0 canvas draws zero-size cells", () => {
    const f = run(
      VvcAdaptiveFilterRenderer,
      frameWith({ qp_grid: qpGrid([1, 2], 2, 1) }),
      0,
      0,
    );
    expect(f.rects.slice(0, 2).every((r) => r.w === 0 && r.h === 0)).toBe(true);
  });
});

describe("VvcInverseMapRenderer", () => {
  it("without a QP grid it says so", () => {
    expect(run(VvcInverseMapRenderer, frameWith({})).texts).toEqual([
      "LMCS data requires QP grid — not available",
    ]);
  });

  it("uniform QP (zero spread): every cell is neutral grey", () => {
    const f = run(
      VvcInverseMapRenderer,
      frameWith({ qp_grid: qpGrid([27, 27, 27], 3, 1) }),
    );
    const cells = f.rects.slice(0, 3).map((r) => r.fill);
    expect(new Set(cells)).toEqual(new Set(["rgba(136,136,136,0.55)"]));
  });

  it("low QP leans orange, high QP leans blue, symmetric around the average", () => {
    const f = run(
      VvcInverseMapRenderer,
      frameWith({ qp_grid: qpGrid([10, 30, 50], 3, 1) }),
    );
    const [low, mid, high] = f.rects.slice(0, 3).map((r) => r.fill);
    expect(mid).toBe("rgba(136,136,136,0.55)");
    const rgb = (s: string) => s.match(/\d+/g)!.slice(0, 3).map(Number);
    expect(rgb(low)[0]).toBeGreaterThan(136);
    expect(rgb(low)[2]).toBeLessThan(136);
    expect(rgb(high)[2]).toBeGreaterThan(136);
    expect(rgb(high)[0]).toBeLessThan(136);
  });

  it("an empty grid draws only the legend bar and labels", () => {
    const f = run(
      VvcInverseMapRenderer,
      frameWith({ qp_grid: qpGrid([], 0, 0) }),
    );
    expect(f.texts).toEqual([
      "−Δ luma (dark)",
      "+Δ luma (light)",
      "⚠ LMCS inverse map approximation (QP proxy)",
    ]);
  });
});

function partition(
  blocks: Array<{ depth: number; tree_type?: number }>,
  coded = 64,
) {
  return {
    coded_width: coded,
    coded_height: coded,
    sb_size: 64,
    blocks: blocks.map((b, i) => ({
      x: i * 8,
      y: 0,
      width: 8,
      height: 8,
      partition: "NONE",
      ...b,
    })),
  } as unknown as FrameInfo["partition_grid"];
}

describe("VVC QP-proxy renderers skip missing QP (-1) like QPMapRenderer (#896)", () => {
  // 30x10 canvas, 3x1 grid: cells are 10x10 at x = 0, 10, 20, y = 0
  const cells = (f: ReturnType<typeof run>) =>
    f.rects.filter((r) => r.y === 0 && r.w === 10 && r.h === 10);

  it("ALF: qp [30, 30, -1] -> both real CTUs applied, the missing one not drawn", () => {
    const f = run(
      VvcAdaptiveFilterRenderer,
      frameWith({ qp_grid: qpGrid([30, 30, -1], 3, 1) }),
      30,
      10,
    );
    expect(cells(f).map((r) => [r.x, r.fill])).toEqual([
      [0, "rgba(68,136,255,0.40)"],
      [10, "rgba(68,136,255,0.40)"],
    ]);
  });

  it("ALF: the average leaves -1 out (20 is below the 30 average of 20 and 40)", () => {
    const f = run(
      VvcAdaptiveFilterRenderer,
      frameWith({ qp_grid: qpGrid([20, 40, -1, -1], 4, 1) }),
      40,
      10,
    );
    expect(cells(f).map((r) => r.fill)).toEqual([
      "rgba(68,136,255,0.40)",
      "rgba(136,136,136,0.15)",
    ]);
  });

  it("ALF: an all-missing grid draws no cell, only the legend and note", () => {
    const f = run(
      VvcAdaptiveFilterRenderer,
      frameWith({ qp_grid: qpGrid([-1, -1, -1], 3, 1) }),
      30,
      10,
    );
    expect(cells(f)).toEqual([]);
    expect(f.texts).toHaveLength(3);
  });

  it("LMCS: qp [27, 27, -1] -> two neutral cells, the missing one not drawn", () => {
    const f = run(
      VvcInverseMapRenderer,
      frameWith({ qp_grid: qpGrid([27, 27, -1], 3, 1) }),
      30,
      10,
    );
    expect(cells(f).map((r) => [r.x, r.fill])).toEqual([
      [0, "rgba(136,136,136,0.55)"],
      [10, "rgba(136,136,136,0.55)"],
    ]);
  });

  it("LMCS: -1 does not widen the spread (10/50 around 30 stay symmetric)", () => {
    const withMissing = run(
      VvcInverseMapRenderer,
      frameWith({ qp_grid: qpGrid([10, 50, -1], 3, 1) }),
      30,
      10,
    );
    const without = run(
      VvcInverseMapRenderer,
      frameWith({ qp_grid: qpGrid([10, 50], 2, 1) }),
      20,
      10,
    );
    expect(cells(withMissing).map((r) => r.fill)).toEqual(
      cells(without).map((r) => r.fill),
    );
  });
});

describe("VvcDualTreeRenderer", () => {
  it("without a partition grid it says so", () => {
    expect(run(VvcDualTreeRenderer, frameWith({})).texts).toEqual([
      "Partition data not available for this frame",
    ]);
  });

  it("no blocks: nothing drawn, no legend", () => {
    const f = run(
      VvcDualTreeRenderer,
      frameWith({ partition_grid: partition([]) }),
    );
    expect(f.rects).toHaveLength(0);
    expect(f.texts).toHaveLength(0);
  });

  it("dual tree: chroma (2) red, luma (0/1/absent) blue, with a legend", () => {
    const f = run(
      VvcDualTreeRenderer,
      frameWith({
        partition_grid: partition([
          { depth: 0, tree_type: 2 },
          { depth: 0, tree_type: 1 },
          { depth: 0 },
        ]),
      }),
    );
    expect(f.rects[0].fill).toBe("rgba(255,68,68,0.15)");
    expect(f.rects[1].fill).toBe("rgba(68,136,255,0.12)");
    expect(f.rects[2].fill).toBe("rgba(68,136,255,0.12)");
    expect(f.texts).toEqual(["Luma tree", "Chroma tree"]);
  });

  it("single tree: shaded by depth, alpha floored at 0.1, no legend", () => {
    const f = run(
      VvcDualTreeRenderer,
      frameWith({
        partition_grid: partition([{ depth: 0 }, { depth: 2 }, { depth: 9 }]),
      }),
    );
    const alpha = (s: string) => Number(s.match(/[\d.]+\)$/)![0].slice(0, -1));
    expect(alpha(f.rects[0].fill)).toBeCloseTo(0.5);
    expect(alpha(f.rects[1].fill)).toBeCloseTo(0.34);
    expect(alpha(f.rects[2].fill)).toBeCloseTo(0.1);
    expect(f.texts).toHaveLength(0);
  });

  it("a 0x0 canvas draws zero-size blocks", () => {
    const f = run(
      VvcDualTreeRenderer,
      frameWith({ partition_grid: partition([{ depth: 0 }, { depth: 1 }]) }),
      0,
      0,
    );
    expect(f.rects.every((r) => r.w === 0 && r.h === 0)).toBe(true);
  });

  it("scales blocks from coded size to canvas size", () => {
    const f = run(
      VvcDualTreeRenderer,
      frameWith({
        partition_grid: partition([{ depth: 0 }, { depth: 0 }], 16),
      }),
      32,
      32,
    );
    expect(f.rects[1]).toMatchObject({ x: 16, y: 0, w: 16, h: 16 });
  });
});
