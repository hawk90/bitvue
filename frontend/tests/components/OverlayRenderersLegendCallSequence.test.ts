/**
 * Characterization tests: overlay renderers' legends, corner notices and footer notes (#559).
 *
 * Same idea as OverlayRenderersCallSequence.test.ts (every `ctx.x = v` and `ctx.f(args)`, in
 * order, snapshotted), but for the renderers that test does not cover and with values recorded
 * verbatim (no whitespace normalisation): moving the hand-drawn legend boxes, inline swatch rows,
 * top-left "not available" boxes and bottom footer notes into shared helpers must not change a
 * single call, argument or colour string.
 */

import { describe, it, expect } from "vitest";
import type { FrameInfo } from "@/types/video";
import { Av1BlockTypeOverlay } from "@/components/panels/OverlayRenderer/renderers/Av1BlockTypeRenderer";
import { AvcMbTypeOverlay } from "@/components/panels/OverlayRenderer/renderers/AvcMbTypeRenderer";
import { AvcRefIdxOverlay } from "@/components/panels/OverlayRenderer/renderers/AvcRefIdxRenderer";
import { VvcDualTreeRenderer } from "@/components/panels/OverlayRenderer/renderers/VvcDualTreeRenderer";
import { VvcAdaptiveFilterRenderer } from "@/components/panels/OverlayRenderer/renderers/VvcAdaptiveFilterRenderer";
import { VvcInverseMapRenderer } from "@/components/panels/OverlayRenderer/renderers/VvcInverseMapRenderer";
import { CodingFlowOverlay } from "@/components/panels/OverlayRenderer/renderers/CodingFlowRenderer";
import { TransformOverlay } from "@/components/panels/OverlayRenderer/renderers/TransformRenderer";
import { PredictionOverlay } from "@/components/panels/OverlayRenderer/renderers/PredictionRenderer";
import { Avs3CcsaoRenderer } from "@/components/panels/OverlayRenderer/renderers/Avs3CcsaoRenderer";
import { Avs3EsaoRenderer } from "@/components/panels/OverlayRenderer/renderers/Avs3EsaoRenderer";
import { JpegXsDequantRenderer } from "@/components/panels/OverlayRenderer/renderers/JpegXsDequantRenderer";
import { JpegXsPrecinctRenderer } from "@/components/panels/OverlayRenderer/renderers/JpegXsPrecinctRenderer";
import { JpegXsTransformRenderer } from "@/components/panels/OverlayRenderer/renderers/JpegXsTransformRenderer";
import { Vc3SegmentRenderer } from "@/components/panels/OverlayRenderer/renderers/Vc3SegmentRenderer";
import { Av1LoopRestorationRenderer } from "@/components/panels/OverlayRenderer/renderers/Av1LoopRestorationRenderer";
import { Av1FilmGrainRenderer } from "@/components/panels/OverlayRenderer/renderers/Av1FilmGrainRenderer";

const W = 320;
const H = 180;

/** Records every property set and method call on a fake 2D context, values verbatim. */
function record(run: (ctx: CanvasRenderingContext2D) => void): string[] {
  const log: string[] = [];
  const fmt = (v: unknown) => JSON.stringify(v);
  const state: Record<string, unknown> = {};
  const ctx = new Proxy(state, {
    get(target, prop: string) {
      if (prop === "measureText") {
        return (text: string) => {
          log.push(`measureText(${fmt(text)}) font=${fmt(target.font)}`);
          return { width: text.length * 7 };
        };
      }
      if (prop === "createLinearGradient") {
        return (...args: unknown[]) => {
          log.push(`createLinearGradient(${args.map(fmt).join(",")})`);
          return {
            addColorStop: (o: number, c: string) =>
              log.push(`addColorStop(${o},${fmt(c)})`),
          };
        };
      }
      if (prop in target) return target[prop];
      return (...args: unknown[]) => {
        log.push(`${prop}(${args.map(fmt).join(",")})`);
      };
    },
    set(target, prop: string, value) {
      target[prop] = value;
      log.push(
        `${prop}=${typeof value === "object" ? "[object]" : fmt(value)}`,
      );
      return true;
    },
  }) as unknown as CanvasRenderingContext2D;
  run(ctx);
  return log;
}

function frameWith(extra: Record<string, unknown>): FrameInfo {
  return {
    frame_index: 0,
    frame_type: "P",
    size: 1000,
    ...extra,
  } as FrameInfo;
}

const bare = frameWith({});
const props = (ctx: CanvasRenderingContext2D, frame: FrameInfo) => ({
  ctx,
  width: W,
  height: H,
  frame,
});

const qpGrid = {
  grid_w: 3,
  grid_h: 2,
  block_w: 64,
  block_h: 64,
  qp: [20, 30, -1, 40, 25, 35],
  qp_min: 20,
  qp_max: 40,
};

const partitionGrid = (treeTypes: Array<number | undefined>) => ({
  coded_width: 128,
  coded_height: 64,
  sb_size: 64,
  blocks: treeTypes.map((tree_type, i) => ({
    x: (i % 2) * 64,
    y: Math.floor(i / 2) * 32,
    width: 64,
    height: 32,
    partition: 0,
    depth: i,
    ...(tree_type === undefined ? {} : { tree_type }),
  })),
});

describe("overlay renderers: top-left 'not available' notices", () => {
  const cases: Array<[string, (ctx: CanvasRenderingContext2D) => void]> = [
    ["VvcDualTree", (c) => VvcDualTreeRenderer(props(c, bare))],
    ["VvcAdaptiveFilter", (c) => VvcAdaptiveFilterRenderer(props(c, bare))],
    ["VvcInverseMap", (c) => VvcInverseMapRenderer(props(c, bare))],
    ["CodingFlow", (c) => CodingFlowOverlay(props(c, bare))],
    ["Transform", (c) => TransformOverlay(props(c, bare))],
    ["Prediction", (c) => PredictionOverlay(props(c, bare))],
  ];
  it.each(cases)("%s", (_name, run) => {
    expect(record(run)).toMatchSnapshot();
  });

  it("legend renderers without data draw nothing", () => {
    expect({
      blockType: record((c) => Av1BlockTypeOverlay(props(c, bare))),
      blockTypeNoMode: record((c) =>
        Av1BlockTypeOverlay(
          props(c, frameWith({ mv_grid: { grid_w: 1, grid_h: 1 } })),
        ),
      ),
      mbType: record((c) => AvcMbTypeOverlay(props(c, bare))),
      mbTypeEmpty: record((c) =>
        AvcMbTypeOverlay(
          props(c, frameWith({ mb_type_grid: { mb_types: [] } })),
        ),
      ),
      mbTypeAllNull: record((c) =>
        AvcMbTypeOverlay(
          props(
            c,
            frameWith({
              mb_type_grid: {
                grid_w: 2,
                grid_h: 1,
                block_w: 16,
                block_h: 16,
                mb_types: [null, null],
              },
            }),
          ),
        ),
      ),
      refIdx: record((c) => AvcRefIdxOverlay(props(c, bare))),
      refIdxEmpty: record((c) =>
        AvcRefIdxOverlay(
          props(c, frameWith({ ref_idx_grid: { ref_idx_l0: [] } })),
        ),
      ),
    }).toMatchSnapshot();
  });
});

describe("overlay renderers: legends with data", () => {
  it("Av1BlockType: every mode incl. NONE and an unknown value", () => {
    const f = frameWith({
      mv_grid: {
        grid_w: 4,
        grid_h: 2,
        block_w: 8,
        block_h: 8,
        mode: [0, 1, 2, 3, 4, 5, 9],
      },
    });
    expect(record((c) => Av1BlockTypeOverlay(props(c, f)))).toMatchSnapshot();
  });

  it("AvcMbType: present types sorted, unknown type, null cell", () => {
    const f = frameWith({
      mb_type_grid: {
        grid_w: 3,
        grid_h: 2,
        block_w: 16,
        block_h: 16,
        mb_types: [10, 0, null, 3, 42, 0],
      },
    });
    expect(record((c) => AvcMbTypeOverlay(props(c, f)))).toMatchSnapshot();
  });

  it("AvcRefIdx: no-L0 first, refs sorted, ref beyond the palette wraps", () => {
    const f = frameWith({
      ref_idx_grid: {
        grid_w: 3,
        grid_h: 2,
        block_w: 16,
        block_h: 16,
        ref_idx_l0: [2, null, 0, 9, 2],
        ref_idx_l1: [],
      },
      // every macroblock was read: a null ref_idx is "no L0 index", not "no data"
      mb_type_grid: {
        grid_w: 3,
        grid_h: 2,
        block_w: 16,
        block_h: 16,
        mb_types: [3, 0, 3, 3, 3, 5],
      },
    });
    expect(record((c) => AvcRefIdxOverlay(props(c, f)))).toMatchSnapshot();
  });

  it("AvcRefIdx: refs only (no intra row)", () => {
    const f = frameWith({
      ref_idx_grid: {
        grid_w: 2,
        grid_h: 1,
        block_w: 16,
        block_h: 16,
        ref_idx_l0: [1, 0],
        ref_idx_l1: [],
      },
    });
    expect(record((c) => AvcRefIdxOverlay(props(c, f)))).toMatchSnapshot();
  });

  it("VvcDualTree: dual-tree data draws the inline legend", () => {
    const f = frameWith({ partition_grid: partitionGrid([0, 2, 1, 2]) });
    expect(record((c) => VvcDualTreeRenderer(props(c, f)))).toMatchSnapshot();
  });

  it("VvcDualTree: no tree_type falls back to depth shading, no legend", () => {
    const f = frameWith({
      partition_grid: partitionGrid([undefined, undefined, undefined]),
    });
    expect(record((c) => VvcDualTreeRenderer(props(c, f)))).toMatchSnapshot();
  });

  it("VvcAdaptiveFilter: cells, inline legend, footer note", () => {
    const f = frameWith({ qp_grid: qpGrid });
    expect(
      record((c) => VvcAdaptiveFilterRenderer(props(c, f))),
    ).toMatchSnapshot();
  });

  it("VvcInverseMap: cells, gradient bar, note", () => {
    const f = frameWith({ qp_grid: qpGrid });
    expect(record((c) => VvcInverseMapRenderer(props(c, f)))).toMatchSnapshot();
  });

  it("CodingFlow: block count box", () => {
    const f = frameWith({ partition_grid: partitionGrid([0, 1]) });
    expect(record((c) => CodingFlowOverlay(props(c, f)))).toMatchSnapshot();
  });
});

describe("codec renderers: legends and footers on a second canvas size", () => {
  // OverlayRenderersCallSequence.test.ts pins these at 640x360 with whitespace-stripped colours;
  // this pins them verbatim at another size so the footer's `height - n` offsets are checked twice.
  it("AVS3 / JPEG XS / VC-3 / AV1 LR / film grain", () => {
    expect({
      ccsao: record((c) =>
        Avs3CcsaoRenderer(
          props(
            c,
            frameWith({
              ccsao_map: {
                grid_w: 2,
                grid_h: 1,
                ctu_size: 64,
                ccsao_applied: [true, false],
                luma_code: [4, 0],
              },
            }),
          ),
        ),
      ),
      esao: record((c) =>
        Avs3EsaoRenderer(
          props(
            c,
            frameWith({
              esao_map: {
                grid_w: 2,
                grid_h: 1,
                ctu_size: 64,
                esao_type: [5, 0],
                esao_class: [0, 0],
              },
            }),
          ),
        ),
      ),
      dequant: record((c) =>
        JpegXsDequantRenderer(
          props(
            c,
            frameWith({
              dequant_map: {
                grid_w: 1,
                grid_h: 1,
                energy: [3],
                labels: ["LL"],
              },
            }),
          ),
        ),
      ),
      precinct: record((c) =>
        JpegXsPrecinctRenderer(
          props(
            c,
            frameWith({
              precinct_map: {
                cols: 1,
                rows: 1,
                precinct_w: 64,
                precinct_h: 64,
                bits: [5],
              },
            }),
          ),
        ),
      ),
      transformDeep: record((c) =>
        JpegXsTransformRenderer(
          props(
            c,
            frameWith({
              transform_map: {
                decomp_h: 7,
                decomp_v: 2,
                nodes: [{ name: "LL", x: 0, y: 0, w: 1, h: 1, level: 0 }],
              },
            }),
          ),
        ),
      ),
      vc3: record((c) =>
        Vc3SegmentRenderer(
          props(c, frameWith({ mb_grid: { cols: 1, rows: 1, bits: [7] } })),
        ),
      ),
      lr: record((c) =>
        Av1LoopRestorationRenderer({
          ...props(c, bare),
          loopRestoration: {
            width: W,
            height: H,
            unitSize: 64,
            yType: 3,
            units: [{ x: 0, y: 0, size: 64, restorationType: 3 }],
          },
        }),
      ),
      grain: record((c) =>
        Av1FilmGrainRenderer({
          ...props(c, bare),
          width: 40,
          height: 20,
          filmGrain: {
            enabled: true,
            seed: 3,
            scalingShift: 11,
            arCoeffLag: 3,
            chromaScalingFromLuma: false,
            overlap: true,
          },
        }),
      ),
    }).toMatchSnapshot();
  });
});

// Coding Flow names superblocks / CTUs ("0A", "1A", ...); H.264's 16-pixel macroblocks are too
// small for a name each -- the labels overlapped each other and every overlay drawn with them.
describe("CodingFlow unit labels", () => {
  const grid = (unit: number) =>
    ({
      coded_width: unit * 2,
      coded_height: unit,
      sb_size: unit,
      blocks: [0, 1].map((i) => ({
        x: i * unit,
        y: 0,
        width: unit,
        height: unit,
        partition: 0,
        depth: 0,
      })),
    }) as unknown as FrameInfo["partition_grid"];
  const labels = (unit: number) =>
    record((c) =>
      CodingFlowOverlay(props(c, frameWith({ partition_grid: grid(unit) }))),
    ).filter((l) => /^fillText\("[0-9]+[A-Z]"/.test(l));

  it("64- and 32-pixel units are named", () => {
    expect(labels(64)).toHaveLength(2);
    expect(labels(64)[0]).toMatch(/^fillText\("0A",2,12\)/);
    expect(labels(32)).toHaveLength(2);
  });

  it("a 16-pixel macroblock grid is not labelled", () => {
    expect(labels(16)).toEqual([]);
  });
});
