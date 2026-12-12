/**
 * services/bridge/frameAnalysis.ts: qp_bytes decoding (little-endian i16, negative values,
 * unaligned views, empty grid, seeded round trip), sidecar error responses and a missing bridge,
 * argument forwarding for out-of-range frame indices, and the camelCase wire adapters with
 * empty lists.
 */
import { describe, it, expect, vi } from "vitest";
import {
  getFrameAnalysis,
  getAv1Features,
  getHrdInfo,
  getCodingFlowAnalysis,
  getDeblockingAnalysis,
  getCodecExtendedInfo,
  getResidualAnalysis,
  deblockingAnalysisFromWire,
  residualAnalysisFromWire,
  type FrameAnalysisWireResult,
  type DeblockingAnalysisWireResult,
  type ResidualAnalysisWireResult,
} from "@/services/bridge/frameAnalysis";
import {
  installBridge,
  resetBridgeAfterEach,
  sidecarError,
} from "@/test/fakeBridge";
import { seededRandom, randInt } from "@/test/seededRandom";

resetBridgeAfterEach();

function i16le(values: number[], leadingPad = 0): Uint8Array {
  const buf = new ArrayBuffer(leadingPad + values.length * 2);
  const view = new DataView(buf);
  values.forEach((v, i) => view.setInt16(leadingPad + i * 2, v, true));
  return new Uint8Array(buf, leadingPad, values.length * 2);
}

function wire(
  qp: number[] | null,
  bytes: Uint8Array = i16le(qp ?? []),
): FrameAnalysisWireResult {
  return {
    frame_index: 3,
    width: 64,
    height: 32,
    ...(qp
      ? {
          qp_grid: {
            grid_w: qp.length,
            grid_h: 1,
            block_w: 8,
            block_h: 8,
            qp_min: 0,
            qp_max: 255,
          },
        }
      : {}),
    qp_bytes: bytes,
  };
}

describe("getFrameAnalysis — qp_bytes", () => {
  it("decodes little-endian i16 values, -1 (missing) and the i16 extremes included", async () => {
    const qp = [0, 1, 255, -1, 32767, -32768];
    const bridge = installBridge({
      getFrameAnalysis: vi.fn().mockResolvedValue(wire(qp)),
    });
    const r = await getFrameAnalysis(3);
    expect(bridge.getFrameAnalysis).toHaveBeenCalledWith(3);
    expect(r.qp_grid?.qp).toEqual(qp);
    expect(r.qp_grid?.grid_w).toBe(6);
    expect("qp_bytes" in r).toBe(false);
    expect(r).toMatchObject({ frame_index: 3, width: 64, height: 32 });
  });

  it("reads a view whose byteOffset is odd (structured clone does not align it)", async () => {
    const bytes = i16le([300, -2], 1);
    expect(bytes.byteOffset).toBe(1);
    installBridge({
      getFrameAnalysis: vi.fn().mockResolvedValue(wire([300, -2], bytes)),
    });
    expect((await getFrameAnalysis(0)).qp_grid?.qp).toEqual([300, -2]);
  });

  it("an empty grid decodes to an empty qp array", async () => {
    installBridge({ getFrameAnalysis: vi.fn().mockResolvedValue(wire([])) });
    expect((await getFrameAnalysis(0)).qp_grid?.qp).toEqual([]);
  });

  it("no qp_grid: none in the result either, whatever qp_bytes holds", async () => {
    installBridge({
      getFrameAnalysis: vi
        .fn()
        .mockResolvedValue(wire(null, new Uint8Array([1, 2]))),
    });
    const r = await getFrameAnalysis(0);
    expect(r.qp_grid).toBeUndefined();
    expect(r.frame_index).toBe(3);
  });

  it.each([1, 2, 3, 99])(
    "seed %i: random i16 grids survive the encode/decode round trip",
    async (seed) => {
      const rand = seededRandom(seed);
      for (let i = 0; i < 25; i++) {
        const qp = Array.from({ length: randInt(rand, 0, 300) }, () =>
          randInt(rand, -32768, 32767),
        );
        installBridge({
          getFrameAnalysis: vi
            .fn()
            .mockResolvedValue(wire(qp, i16le(qp, randInt(rand, 0, 3)))),
        });
        expect((await getFrameAnalysis(i)).qp_grid?.qp).toEqual(qp);
      }
    },
  );
});

describe("getFrameAnalysis — malformed qp_bytes (#896)", () => {
  // bitvue-sidecar's get_frame_analysis_command writes `i16::to_le_bytes` per value, so a
  // well-formed qp_bytes always has an even length.
  it.each([1, 3, 257])(
    "an odd length (%i bytes) rejects with a clear error instead of a RangeError",
    async (n) => {
      installBridge({
        getFrameAnalysis: vi
          .fn()
          .mockResolvedValue(wire([0], new Uint8Array(n))),
      });
      const err = await getFrameAnalysis(0).catch((e: unknown) => e);
      expect(err).toBeInstanceOf(Error);
      expect(err).not.toBeInstanceOf(RangeError);
      expect((err as Error).message).toMatch(
        new RegExp(`qp_bytes.*${n} bytes.*2 bytes`),
      );
    },
  );

  it("an odd length is not an error when there is no qp_grid to decode", async () => {
    installBridge({
      getFrameAnalysis: vi
        .fn()
        .mockResolvedValue(wire(null, new Uint8Array(3))),
    });
    expect((await getFrameAnalysis(0)).qp_grid).toBeUndefined();
  });
});

describe("getFrameAnalysis — qp count must match the grid (#899)", () => {
  // grid_w=4 x grid_h=1 in every case; the renderers index qp[by*grid_w+bx], so a short qp
  // would read `undefined` and a long one would draw a shifted grid.
  const grid4 = (bytes: Uint8Array): FrameAnalysisWireResult =>
    wire([0, 0, 0, 0], bytes);

  it.each([
    [0, "empty"],
    [3, "one short"],
    [5, "one extra"],
    [8, "twice"],
  ])("%i values for a 4x1 grid (%s) rejects naming both counts", async (n) => {
    installBridge({
      getFrameAnalysis: vi
        .fn()
        .mockResolvedValue(grid4(i16le(new Array<number>(n).fill(7)))),
    });
    const err = await getFrameAnalysis(0).catch((e: unknown) => e);
    expect(err).toBeInstanceOf(Error);
    expect((err as Error).message).toMatch(
      new RegExp(`qp_bytes.*${n} values.*4x1.*4`),
    );
  });

  it("a 2D grid checks grid_w * grid_h, not grid_w alone", async () => {
    const w = wire([1, 2, 3], i16le([1, 2, 3, 4, 5, 6]));
    w.qp_grid = { ...w.qp_grid!, grid_w: 3, grid_h: 2 };
    installBridge({ getFrameAnalysis: vi.fn().mockResolvedValue(w) });
    expect((await getFrameAnalysis(0)).qp_grid?.qp).toEqual([1, 2, 3, 4, 5, 6]);

    const short = wire([1, 2, 3], i16le([1, 2, 3]));
    short.qp_grid = { ...short.qp_grid!, grid_w: 3, grid_h: 2 };
    installBridge({ getFrameAnalysis: vi.fn().mockResolvedValue(short) });
    await expect(getFrameAnalysis(0)).rejects.toThrow(/3 values.*3x2.*6/);
  });
});

describe("frame analysis calls — sidecar errors and a missing bridge", () => {
  const calls = [
    ["getFrameAnalysis", () => getFrameAnalysis(9999)],
    ["getAv1Features", () => getAv1Features(9999)],
    ["getCodingFlowAnalysis", () => getCodingFlowAnalysis(9999)],
    ["getDeblockingAnalysis", () => getDeblockingAnalysis(9999)],
    ["getCodecExtendedInfo", () => getCodecExtendedInfo(9999)],
    ["getResidualAnalysis", () => getResidualAnalysis(9999)],
    ["getHrdInfo", () => getHrdInfo()],
  ] as const;

  it.each(calls)(
    "%s rejects with the sidecar's own error",
    async (name, call) => {
      const e = sidecarError("OUT_OF_RANGE", "frame 9999 of 10");
      installBridge({ [name]: vi.fn().mockRejectedValue(e) });
      await expect(call()).rejects.toBe(e);
    },
  );

  it.each(calls)(
    "%s without a bridge rejects (does not throw synchronously)",
    async (_n, call) => {
      let promise: Promise<unknown> | undefined;
      expect(() => {
        promise = call();
      }).not.toThrow();
      await expect(promise).rejects.toThrow(/window\.bitvue is unavailable/);
    },
  );

  it.each([
    ["getAv1Features", getAv1Features],
    ["getCodingFlowAnalysis", getCodingFlowAnalysis],
    ["getDeblockingAnalysis", getDeblockingAnalysis],
    ["getCodecExtendedInfo", getCodecExtendedInfo],
    ["getResidualAnalysis", getResidualAnalysis],
  ] as const)(
    "%s forwards any frame index (-1, 0, huge) and returns the wire result as is",
    async (name, fn) => {
      const result = { frame_index: -1 };
      const m = vi.fn().mockResolvedValue(result);
      installBridge({ [name]: m });
      for (const idx of [-1, 0, Number.MAX_SAFE_INTEGER]) {
        expect(await fn(idx)).toBe(result);
        expect(m).toHaveBeenLastCalledWith(idx);
      }
    },
  );

  it("getAv1Features passes null sections through (no CDEF / LR / grain / superres)", async () => {
    const empty = {
      frame_index: 0,
      cdef: null,
      loop_restoration: null,
      film_grain: null,
      super_resolution: null,
    };
    installBridge({ getAv1Features: vi.fn().mockResolvedValue(empty) });
    expect(await getAv1Features(0)).toEqual(empty);
  });
});

describe("deblockingAnalysisFromWire", () => {
  const base: DeblockingAnalysisWireResult = {
    frame_index: 0,
    width: 16,
    height: 16,
    edges: [],
    params: {
      level: [0, 0, 0, 0],
      sharpness: 0,
      delta_enabled: false,
      ref_deltas: [],
      mode_deltas: [],
    },
    stats: {
      edge_segments: 0,
      filtered_segments: 0,
      unfiltered_segments: 0,
      filtered_16: 0,
      filtered_8: 0,
      filtered_4: 0,
    },
  };

  it("no edges gives an empty list and zero stats", () => {
    const d = deblockingAnalysisFromWire(base);
    expect(d.edges).toEqual([]);
    expect(d.stats).toEqual({
      edgeSegments: 0,
      filteredSegments: 0,
      filtered16: 0,
      filtered8: 0,
      filtered4: 0,
      unfilteredSegments: 0,
    });
    expect(d.params.refDeltas).toEqual([]);
  });

  it("renames every field and keeps the edge order", () => {
    const d = deblockingAnalysisFromWire({
      ...base,
      edges: [
        {
          x: 0,
          y: 4,
          length: 8,
          orientation: "vertical",
          filter_size: 16,
          filtered: true,
          level: 63,
        },
        {
          x: 8,
          y: 0,
          length: 4,
          orientation: "horizontal",
          filter_size: 4,
          filtered: false,
          level: 0,
        },
      ],
      params: {
        level: [1, 2, 3, 4],
        sharpness: 7,
        delta_enabled: true,
        ref_deltas: [1, 0, 0, 0, -1, 0, -1, -1],
        mode_deltas: [0, 0],
      },
      stats: { ...base.stats, edge_segments: 3, filtered_16: 1 },
    });
    expect(d.edges).toEqual([
      {
        x: 0,
        y: 4,
        length: 8,
        orientation: "vertical",
        level: 63,
        filtered: true,
        filterSize: 16,
      },
      {
        x: 8,
        y: 0,
        length: 4,
        orientation: "horizontal",
        level: 0,
        filtered: false,
        filterSize: 4,
      },
    ]);
    expect(d.params).toEqual({
      level: [1, 2, 3, 4],
      sharpness: 7,
      deltaEnabled: true,
      refDeltas: [1, 0, 0, 0, -1, 0, -1, -1],
      modeDeltas: [0, 0],
    });
    expect(d.stats.edgeSegments).toBe(3);
    expect(d.stats.filtered16).toBe(1);
  });
});

describe("residualAnalysisFromWire", () => {
  const stats = {
    min: -5,
    max: 9,
    mean: 0.5,
    variance: 2.25,
    energy: 100,
    zero_count: 10,
    non_zero_count: 6,
  };

  it("no blocks gives an empty list", () => {
    const r = residualAnalysisFromWire({
      frame_index: 0,
      width: 0,
      height: 0,
      coefficient_stats: stats,
      block_residuals: [],
    });
    expect(r.blocks).toEqual([]);
    expect(r.coefficientStats).toEqual({
      min: -5,
      max: 9,
      mean: 0.5,
      variance: 2.25,
      energy: 100,
      zeroCount: 10,
      nonZeroCount: 6,
    });
  });

  it("renames block fields", () => {
    const w: ResidualAnalysisWireResult = {
      frame_index: 1,
      width: 8,
      height: 8,
      coefficient_stats: stats,
      block_residuals: [
        {
          x: 0,
          y: 0,
          width: 8,
          height: 8,
          energy: 3,
          max_coeff: 2,
          non_zeros: 1,
        },
      ],
    };
    expect(residualAnalysisFromWire(w).blocks).toEqual([
      { x: 0, y: 0, width: 8, height: 8, energy: 3, maxCoeff: 2, nonZeros: 1 },
    ]);
  });
});
