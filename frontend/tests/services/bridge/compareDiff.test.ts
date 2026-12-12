/**
 * services/bridge/compareDiff.ts: every debug-YUV and A/B compare call forwards its arguments
 * unchanged (boundary values included), passes the sidecar's result through (failed loads, no
 * aligned frame, no diff found, empty heatmaps), and rejects with the sidecar's error or a
 * missing-bridge error.
 */
import { describe, it, expect, vi } from "vitest";
import {
  loadDebugYuv,
  unloadDebugYuv,
  setDebugYuvOffset,
  setDebugYuvCrop,
  getYuvDiffMetrics,
  getYuvDiffMetricsAll,
  findFirstDiffFrame,
  getDebugYuvFrame,
  createCompareWorkspace,
  getAlignedFrame,
  setSyncMode,
  setManualOffset,
  resetOffset,
  getDiffFrame,
  findFirstDiffFrameAb,
  type LoadDebugYuvParams,
  type DiffHeatmapResult,
} from "@/services/bridge/compareDiff";
import { SyncMode } from "@/types/video";
import {
  installBridge,
  resetBridgeAfterEach,
  sidecarError,
} from "@/test/fakeBridge";

resetBridgeAfterEach();

type Bridge = NonNullable<Window["bitvue"]>;

/** [bridge method, call through the wrapper, arguments the bridge must see] */
const FORWARDING: Array<[keyof Bridge, () => Promise<unknown>, unknown[]]> = [
  [
    "loadDebugYuv",
    () =>
      loadDebugYuv({
        path: "/r.yuv",
        width: 1,
        height: 1,
        format: "i444",
        bitdepth: 16,
        picture_offset: -3,
        crop: { left: 0, right: 0, top: 0, bottom: 0 },
      }),
    [
      {
        path: "/r.yuv",
        width: 1,
        height: 1,
        format: "i444",
        bitdepth: 16,
        picture_offset: -3,
        crop: { left: 0, right: 0, top: 0, bottom: 0 },
      },
    ],
  ],
  ["unloadDebugYuv", () => unloadDebugYuv(), []],
  ["setDebugYuvOffset", () => setDebugYuvOffset(-9999), [-9999]],
  [
    "setDebugYuvCrop",
    () => setDebugYuvCrop({ left: 1, right: 2, top: 3, bottom: 4 }),
    [{ left: 1, right: 2, top: 3, bottom: 4 }],
  ],
  ["getYuvDiffMetrics", () => getYuvDiffMetrics(0), [0]],
  ["getYuvDiffMetricsAll", () => getYuvDiffMetricsAll(), []],
  ["findFirstDiffFrame", () => findFirstDiffFrame(), []],
  [
    "getDebugYuvFrame",
    () => getDebugYuvFrame(5, "diff"),
    [5, "diff", undefined],
  ],
  ["createCompareWorkspace", () => createCompareWorkspace(), []],
  ["getAlignedFrame", () => getAlignedFrame(-1), [-1]],
  ["setSyncMode", () => setSyncMode(SyncMode.Full), [SyncMode.Full]],
  ["setManualOffset", () => setManualOffset(0), [0]],
  ["resetOffset", () => resetOffset(), []],
  ["getDiffFrame", () => getDiffFrame(7, "signed"), [7, "signed", undefined]],
  ["getDiffFrame", () => getDiffFrame(7, "abs", 0), [7, "abs", 0]],
  ["findFirstDiffFrameAb", () => findFirstDiffFrameAb(), []],
];

describe("compareDiff wrappers", () => {
  it.each(FORWARDING)(
    "%s forwards its arguments and returns the bridge's result",
    async (method, call, args) => {
      const result = { marker: method };
      const m = vi.fn().mockResolvedValue(result);
      installBridge({ [method]: m });
      expect(await call()).toBe(result);
      expect(m).toHaveBeenCalledTimes(1);
      expect(m.mock.calls[0]).toEqual(args);
    },
  );

  it.each(FORWARDING)(
    "%s rejects with the sidecar's error object",
    async (method, call) => {
      const e = sidecarError("NO_DEBUG_YUV", "no reference loaded");
      installBridge({ [method]: vi.fn().mockRejectedValue(e) });
      await expect(call()).rejects.toBe(e);
    },
  );

  it.each(FORWARDING)(
    "%s without a bridge rejects instead of throwing",
    async (_m, call) => {
      let p: Promise<unknown> | undefined;
      expect(() => {
        p = call();
      }).not.toThrow();
      await expect(p).rejects.toThrow(/window\.bitvue is unavailable/);
    },
  );

  it("a non-Error rejection (string, undefined) also comes through unchanged", async () => {
    installBridge({
      getYuvDiffMetrics: vi.fn().mockRejectedValue("frame 3 past the end"),
      getAlignedFrame: vi.fn().mockRejectedValue(undefined),
    });
    await expect(getYuvDiffMetrics(3)).rejects.toBe("frame 3 past the end");
    await expect(getAlignedFrame(0)).rejects.toBeUndefined();
  });
});

describe("compareDiff results the callers must handle", () => {
  it("a failed load is a resolved result with success:false, not a rejection", async () => {
    const failed = {
      success: false,
      frame_count: 0,
      frame_size: 0,
      error: "file is 10 bytes, one 1920x1080 i420 frame is 3110400",
    };
    installBridge({ loadDebugYuv: vi.fn().mockResolvedValue(failed) });
    const params: LoadDebugYuvParams = {
      path: "/short.yuv",
      width: 1920,
      height: 1080,
      format: "i420",
      bitdepth: 8,
    };
    expect(await loadDebugYuv(params)).toEqual(failed);
  });

  it("no aligned B frame and no diff found pass through as null", async () => {
    installBridge({
      getAlignedFrame: vi
        .fn()
        .mockResolvedValue({ stream_b_frame_idx: null, quality: null }),
      findFirstDiffFrameAb: vi
        .fn()
        .mockResolvedValue({ frame_index: null, total_checked: 0 }),
    });
    expect(await getAlignedFrame(100)).toEqual({
      stream_b_frame_idx: null,
      quality: null,
    });
    expect(await findFirstDiffFrameAb()).toEqual({
      frame_index: null,
      total_checked: 0,
    });
  });

  it("an empty heatmap passes through untouched", async () => {
    const empty: DiffHeatmapResult = {
      frame_width: 0,
      frame_height: 0,
      heatmap_width: 0,
      heatmap_height: 0,
      values: [],
      mode: "abs",
      min_value: 0,
      max_value: 0,
    };
    installBridge({ getDiffFrame: vi.fn().mockResolvedValue(empty) });
    expect(await getDiffFrame(0, "abs")).toEqual(empty);
  });

  it("getDebugYuvFrame forwards the amplify factor when given", async () => {
    const m = vi.fn().mockResolvedValue({});
    installBridge({ getDebugYuvFrame: m });
    await getDebugYuvFrame(0, "amplified", 64);
    expect(m).toHaveBeenCalledWith(0, "amplified", 64);
  });
});
