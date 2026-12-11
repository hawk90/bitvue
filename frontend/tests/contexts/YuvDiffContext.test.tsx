/**
 * YuvDiffContext: whole-stream PSNR/SSIM (#606) -- computed in one bridge call, dropped when the
 * reference, offset or crop changes, and a failed run is reported instead of swallowed.
 */
import { describe, it, expect, vi, beforeEach } from "vitest";
import { renderHook, act } from "@testing-library/react";
import type { ReactNode } from "react";

const bridge = vi.hoisted(() => ({
  loadDebugYuv: vi.fn(),
  unloadDebugYuv: vi.fn(),
  setDebugYuvOffset: vi.fn(),
  setDebugYuvCrop: vi.fn(),
  getYuvDiffMetrics: vi.fn(),
  getYuvDiffMetricsAll: vi.fn(),
  findFirstDiffFrame: vi.fn(),
}));

vi.mock("@/services/electronBridgeService", () => ({
  loadDebugYuv: bridge.loadDebugYuv,
  unloadDebugYuv: bridge.unloadDebugYuv,
  setDebugYuvOffset: bridge.setDebugYuvOffset,
  setDebugYuvCrop: bridge.setDebugYuvCrop,
  getYuvDiffMetrics: bridge.getYuvDiffMetrics,
  getYuvDiffMetricsAll: bridge.getYuvDiffMetricsAll,
  findFirstDiffFrame: bridge.findFirstDiffFrame,
}));

import { YuvDiffProvider, useYuvDiff } from "@/contexts/YuvDiffContext";

const wrapper = ({ children }: { children: ReactNode }) => (
  <YuvDiffProvider>{children}</YuvDiffProvider>
);

const frame = (i: number, psnr: number) => ({
  frame_index: i,
  psnr_y: psnr,
  psnr_u: psnr,
  psnr_v: psnr,
  psnr_avg: psnr,
  ssim_y: 0.9,
  max_diff_y: 3,
  has_mismatch: true,
});

const ALL = {
  frame_count: 2,
  average_psnr: 39,
  average_ssim: 0.9,
  frames: [frame(0, 40), frame(1, 38)],
};

async function loaded() {
  const hook = renderHook(() => useYuvDiff(), { wrapper });
  await act(async () => {
    await hook.result.current.loadFile({
      path: "/tmp/ref.yuv",
      width: 16,
      height: 16,
      format: "i420",
      bitdepth: 8,
    });
  });
  return hook;
}

describe("YuvDiffContext whole-stream metrics", () => {
  beforeEach(() => {
    Object.values(bridge).forEach((m) => m.mockReset());
    bridge.loadDebugYuv.mockResolvedValue({ success: true, frame_count: 5 });
    bridge.unloadDebugYuv.mockResolvedValue(undefined);
    bridge.setDebugYuvOffset.mockResolvedValue(undefined);
    bridge.setDebugYuvCrop.mockResolvedValue(undefined);
  });

  it("does nothing until a reference is loaded", async () => {
    const hook = renderHook(() => useYuvDiff(), { wrapper });
    await act(async () => {
      await hook.result.current.computeStreamMetrics();
    });
    expect(bridge.getYuvDiffMetricsAll).not.toHaveBeenCalled();
    expect(hook.result.current.streamMetrics).toBeNull();
  });

  it("stores the one-call result", async () => {
    bridge.getYuvDiffMetricsAll.mockResolvedValueOnce(ALL);
    const hook = await loaded();
    await act(async () => {
      await hook.result.current.computeStreamMetrics();
    });
    expect(bridge.getYuvDiffMetricsAll).toHaveBeenCalledTimes(1);
    expect(hook.result.current.streamMetrics).toEqual(ALL);
    expect(hook.result.current.loading).toBe(false);
  });

  it("drops the result when the offset or the crop changes, since both change what was compared", async () => {
    bridge.getYuvDiffMetricsAll.mockResolvedValue(ALL);
    const hook = await loaded();
    await act(async () => {
      await hook.result.current.computeStreamMetrics();
    });
    act(() => hook.result.current.setPictureOffset(1));
    expect(hook.result.current.streamMetrics).toBeNull();

    await act(async () => {
      await hook.result.current.computeStreamMetrics();
    });
    expect(hook.result.current.streamMetrics).not.toBeNull();
    await act(async () => {
      await hook.result.current.setCrop({
        left: 2,
        right: 0,
        top: 0,
        bottom: 0,
      });
    });
    expect(hook.result.current.streamMetrics).toBeNull();
  });

  it("drops the result when another reference is loaded", async () => {
    bridge.getYuvDiffMetricsAll.mockResolvedValue(ALL);
    const hook = await loaded();
    await act(async () => {
      await hook.result.current.computeStreamMetrics();
    });
    await act(async () => {
      await hook.result.current.loadFile({
        path: "/tmp/other.yuv",
        width: 16,
        height: 16,
        format: "i420",
        bitdepth: 8,
      });
    });
    expect(hook.result.current.streamMetrics).toBeNull();
  });

  it("reports a failed run as an error and keeps no stale result", async () => {
    bridge.getYuvDiffMetricsAll.mockRejectedValueOnce(
      new Error(
        "decoded frame 0 is 8x8 but reference frame (after crop) is 16x16",
      ),
    );
    const hook = await loaded();
    await act(async () => {
      await hook.result.current.computeStreamMetrics();
    });
    expect(hook.result.current.streamMetrics).toBeNull();
    expect(hook.result.current.error).toContain("8x8");
    expect(hook.result.current.loading).toBe(false);
  });
});

const CROP = { left: 2, right: 0, top: 4, bottom: 0 };
const NO_CROP = { left: 0, right: 0, top: 0, bottom: 0 };
const REFUSED =
  "bitvue-sidecar request failed [INVALID_RANGE]: crop L0 R0 T16 B0 leaves nothing of a 16x16 frame";

describe("YuvDiffContext crop (#736)", () => {
  beforeEach(() => {
    Object.values(bridge).forEach((m) => m.mockReset());
    bridge.loadDebugYuv.mockResolvedValue({ success: true, frame_count: 5 });
    bridge.unloadDebugYuv.mockResolvedValue(undefined);
    bridge.setDebugYuvCrop.mockResolvedValue(undefined);
    bridge.getYuvDiffMetricsAll.mockResolvedValue(ALL);
  });

  it("takes on a crop only once the sidecar accepted it", async () => {
    let accept!: () => void;
    bridge.setDebugYuvCrop.mockReturnValueOnce(
      new Promise<void>((resolve) => (accept = resolve)),
    );
    const hook = await loaded();
    let pending!: Promise<void>;
    act(() => {
      pending = hook.result.current.setCrop(CROP);
    });
    expect(bridge.setDebugYuvCrop).toHaveBeenCalledWith(CROP);
    expect(hook.result.current.crop).toEqual(NO_CROP);
    await act(async () => {
      accept();
      await pending;
    });
    expect(hook.result.current.crop).toEqual(CROP);
  });

  it("keeps the crop and the whole-stream result when the sidecar refuses a crop", async () => {
    const hook = await loaded();
    await act(async () => {
      await hook.result.current.setCrop(CROP);
      await hook.result.current.computeStreamMetrics();
    });
    bridge.setDebugYuvCrop.mockRejectedValueOnce(new Error(REFUSED));
    let refusal: unknown;
    await act(async () => {
      await hook.result.current
        .setCrop({ left: 0, right: 0, top: 16, bottom: 0 })
        .catch((e: unknown) => (refusal = e));
    });
    expect((refusal as Error).message).toBe(REFUSED);
    expect(hook.result.current.crop).toEqual(CROP);
    expect(hook.result.current.streamMetrics).toEqual(ALL);
  });

  it("a reloaded reference has the crop it was loaded with, not the previous file's", async () => {
    const hook = await loaded();
    await act(async () => {
      await hook.result.current.setCrop(CROP);
    });
    await act(async () => {
      await hook.result.current.loadFile({
        path: "/tmp/other.yuv",
        width: 16,
        height: 16,
        format: "i420",
        bitdepth: 8,
      });
    });
    expect(hook.result.current.crop).toEqual(NO_CROP);

    const given = { left: 0, right: 2, top: 0, bottom: 2 };
    await act(async () => {
      await hook.result.current.loadFile({
        path: "/tmp/third.yuv",
        width: 16,
        height: 16,
        format: "i420",
        bitdepth: 8,
        crop: given,
      });
    });
    expect(hook.result.current.crop).toEqual(given);
  });

  it("a failed load keeps the crop of the reference still loaded", async () => {
    const hook = await loaded();
    await act(async () => {
      await hook.result.current.setCrop(CROP);
    });
    bridge.loadDebugYuv.mockResolvedValueOnce({
      success: false,
      error: "no such file",
    });
    await act(async () => {
      await hook.result.current.loadFile({
        path: "/tmp/missing.yuv",
        width: 16,
        height: 16,
        format: "i420",
        bitdepth: 8,
      });
    });
    expect(hook.result.current.crop).toEqual(CROP);
  });

  it("unloading forgets the crop", async () => {
    const hook = await loaded();
    await act(async () => {
      await hook.result.current.setCrop(CROP);
    });
    act(() => hook.result.current.unloadFile());
    expect(hook.result.current.crop).toEqual(NO_CROP);
  });
});
