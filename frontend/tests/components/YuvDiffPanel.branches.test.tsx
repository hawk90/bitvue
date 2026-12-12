/**
 * YuvDiffPanel branches with the real YuvDiffProvider over a mocked bridge: not loaded, file
 * name from POSIX/Windows paths, display modes and the amplify slider, per-frame metrics for
 * this frame vs another frame, the ∞ PSNR boundary, a failing metrics call, all-frames with
 * null averages and an empty frame list, offset input (invalid text ignored), find-first-diff
 * with and without a mismatch, auto reload, crop dialog cancel, unload.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, screen, fireEvent, act } from "@/test/test-utils";
import type { YuvDiffMetricsResult } from "@/services/electronBridgeService";

const bridge = vi.hoisted(() => ({
  loadDebugYuv: vi.fn(),
  unloadDebugYuv: vi.fn(),
  setDebugYuvOffset: vi.fn(),
  setDebugYuvCrop: vi.fn(),
  getYuvDiffMetrics: vi.fn(),
  getYuvDiffMetricsAll: vi.fn(),
  findFirstDiffFrame: vi.fn(),
}));

vi.mock("@/services/electronBridgeService", () => ({ ...bridge }));

import { YuvDiffProvider, useYuvDiff } from "@/contexts/YuvDiffContext";
import { YuvDiffPanel } from "@/components/panels/YuvDiffPanel";

let load: (path?: string) => Promise<void>;
function Loader() {
  const { loadFile } = useYuvDiff();
  load = (path = "/tmp/clips/ref_1920x1080.yuv") =>
    loadFile({ path, width: 16, height: 16, format: "i420", bitdepth: 8 });
  return null;
}

function metrics(
  over: Partial<YuvDiffMetricsResult> = {},
): YuvDiffMetricsResult {
  return {
    frame_index: 0,
    psnr_y: 42.346,
    psnr_u: 43,
    psnr_v: 44,
    psnr_avg: 42.5,
    ssim_y: 0.99456,
    max_diff_y: 3,
    has_mismatch: false,
    ...over,
  };
}

async function mount(
  opts: { frame?: number; path?: string; onJump?: (i: number) => void } = {},
) {
  const onJump = opts.onJump ?? vi.fn();
  const utils = render(
    <YuvDiffProvider>
      <Loader />
      <YuvDiffPanel
        currentFrameIndex={opts.frame ?? 0}
        onJumpToFrame={onJump}
      />
    </YuvDiffProvider>,
  );
  await act(async () => {
    await load(opts.path);
  });
  return { ...utils, onJump };
}

beforeEach(() => {
  Object.values(bridge).forEach((m) => m.mockReset());
  bridge.loadDebugYuv.mockResolvedValue({ success: true, frame_count: 5 });
  bridge.unloadDebugYuv.mockResolvedValue(undefined);
  bridge.setDebugYuvOffset.mockResolvedValue(undefined);
  bridge.setDebugYuvCrop.mockResolvedValue(undefined);
});

describe("YuvDiffPanel — before / after a reference is loaded", () => {
  it("not loaded: only the hint", () => {
    render(
      <YuvDiffProvider>
        <YuvDiffPanel currentFrameIndex={0} />
      </YuvDiffProvider>,
    );
    expect(screen.getByText(/No debug YUV loaded/)).toBeInTheDocument();
    expect(screen.queryByText("Find First Diff")).toBeNull();
  });

  it.each([
    [
      "refused (success:false)",
      {
        success: false,
        frame_count: 0,
        frame_size: 0,
        error: "file shorter than one frame",
      },
      "file shorter than one frame",
    ],
    [
      "refused without a reason",
      { success: false, frame_count: 0, frame_size: 0, error: null },
      "Failed to load YUV file",
    ],
  ])(
    "a %s load shows why, next to the hint (#895)",
    async (_n, result, message) => {
      bridge.loadDebugYuv.mockResolvedValue(result);
      await mount();
      expect(screen.getByText(/No debug YUV loaded/)).toBeInTheDocument();
      expect(screen.getByRole("alert")).toHaveTextContent(message);
    },
  );

  it("a rejected load shows the sidecar's message; a later good load clears it (#895)", async () => {
    bridge.loadDebugYuv.mockRejectedValueOnce(
      new Error("bitvue-sidecar request failed [IO]: no such file"),
    );
    await mount();
    expect(screen.getByRole("alert")).toHaveTextContent(
      "bitvue-sidecar request failed [IO]: no such file",
    );
    await act(async () => {
      await load();
    });
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByText("5 frames")).toBeInTheDocument();
  });

  it("the empty state shows no alert before any load", () => {
    render(
      <YuvDiffProvider>
        <YuvDiffPanel currentFrameIndex={0} />
      </YuvDiffProvider>,
    );
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it.each([
    ["/tmp/clips/ref_1920x1080.yuv", "ref_1920x1080.yuv"],
    ["C:\\clips\\win ref.yuv", "win ref.yuv"],
    ["bare.yuv", "bare.yuv"],
  ])("shows the file name of %s", async (path, name) => {
    await mount({ path });
    expect(screen.getByText(name)).toBeInTheDocument();
    expect(screen.getByText("5 frames")).toBeInTheDocument();
  });

  it("unload returns to the empty state", async () => {
    await mount();
    await act(async () => {
      fireEvent.click(screen.getByTitle("Unload reference YUV"));
    });
    expect(bridge.unloadDebugYuv).toHaveBeenCalled();
    expect(screen.getByText(/No debug YUV loaded/)).toBeInTheDocument();
  });
});

describe("YuvDiffPanel — display mode", () => {
  it("one pressed mode at a time; the slider only in Amplified", async () => {
    await mount();
    expect(screen.getByRole("button", { name: "Decoded" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    expect(screen.queryByLabelText("Amplification factor")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Amplified" }));
    const pressed = screen
      .getAllByRole("button", { pressed: true })
      .map((b) => b.textContent);
    expect(pressed).toEqual(["Amplified"]);
    const slider = screen.getByLabelText("Amplification factor");
    expect(screen.getByText("×8")).toBeInTheDocument();
    fireEvent.change(slider, { target: { value: "64" } });
    expect(screen.getByText("×64")).toBeInTheDocument();
    fireEvent.change(slider, { target: { value: "1" } });
    expect(screen.getByText("×1")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Diff" }));
    expect(screen.queryByLabelText("Amplification factor")).toBeNull();
  });
});

describe("YuvDiffPanel — per-frame metrics", () => {
  it("shows PSNR/SSIM/MaxΔ for the current frame, MISMATCH only when flagged", async () => {
    bridge.getYuvDiffMetrics.mockResolvedValue(metrics());
    await mount();
    await act(async () => {
      fireEvent.click(screen.getByText("⟳ Metrics"));
    });
    expect(bridge.getYuvDiffMetrics).toHaveBeenCalledWith(0);
    expect(screen.getByText("42.35 dB")).toBeInTheDocument();
    expect(screen.getByText("0.9946")).toBeInTheDocument();
    expect(screen.queryByText("MISMATCH")).toBeNull();
  });

  it("metrics of another frame are not shown for this one", async () => {
    bridge.getYuvDiffMetrics.mockResolvedValue(metrics({ frame_index: 3 }));
    await mount({ frame: 0 });
    await act(async () => {
      fireEvent.click(screen.getByText("⟳ Metrics"));
    });
    expect(screen.getByText("— press ⟳ to compute —")).toBeInTheDocument();
  });

  it.each([
    [99.99, "∞ dB"],
    [100, "∞ dB"],
    [99.98, "99.98 dB"],
    [0, "0.00 dB"],
  ])("PSNR %s reads %s", async (psnr, text) => {
    bridge.getYuvDiffMetrics.mockResolvedValue(
      metrics({ psnr_y: psnr, psnr_avg: 1, has_mismatch: true }),
    );
    await mount();
    await act(async () => {
      fireEvent.click(screen.getByText("⟳ Metrics"));
    });
    expect(screen.getByText(text)).toBeInTheDocument();
    expect(screen.getByText("MISMATCH")).toBeInTheDocument();
  });

  it("a failing metrics call leaves the placeholder and no error banner", async () => {
    bridge.getYuvDiffMetrics.mockRejectedValue(
      new Error("frame 0 past the end"),
    );
    const { container } = await mount();
    await act(async () => {
      fireEvent.click(screen.getByText("⟳ Metrics"));
    });
    expect(screen.getByText("— press ⟳ to compute —")).toBeInTheDocument();
    expect(container.querySelector(".yuv-diff-error")).toBeNull();
  });
});

describe("YuvDiffPanel — all frames", () => {
  it("null averages read —, an empty frame list offers no Worst button", async () => {
    bridge.getYuvDiffMetricsAll.mockResolvedValue({
      frame_count: 2,
      average_psnr: null,
      average_ssim: null,
      frames: [],
    });
    await mount();
    await act(async () => {
      fireEvent.click(screen.getByText("All Frames"));
    });
    expect(screen.getByText("— dB")).toBeInTheDocument();
    expect(screen.getByText("—")).toBeInTheDocument();
    expect(screen.queryByText(/Worst:/)).toBeNull();
  });

  it("a failing all-frames call shows the error", async () => {
    bridge.getYuvDiffMetricsAll.mockRejectedValue(new Error("decode failed"));
    await mount();
    await act(async () => {
      fireEvent.click(screen.getByText("All Frames"));
    });
    expect(screen.getByText("decode failed")).toBeInTheDocument();
    expect(
      screen.getByText("— press All Frames to compute —"),
    ).toBeInTheDocument();
  });

  it("ties in PSNR keep the first lowest frame as Worst", async () => {
    bridge.getYuvDiffMetricsAll.mockResolvedValue({
      frame_count: 3,
      average_psnr: 30,
      average_ssim: 0.9,
      frames: [
        metrics({ frame_index: 0, psnr_avg: 40 }),
        metrics({ frame_index: 1, psnr_avg: 20 }),
        metrics({ frame_index: 2, psnr_avg: 20 }),
      ],
    });
    const { onJump } = await mount();
    await act(async () => {
      fireEvent.click(screen.getByText("All Frames"));
    });
    fireEvent.click(screen.getByText("Worst: #1 (20.00 dB)"));
    expect(onJump).toHaveBeenCalledWith(1);
  });
});

describe("YuvDiffPanel — controls", () => {
  it("offset: numbers go to the sidecar, non-numbers are ignored", async () => {
    await mount();
    const input = screen.getByTitle(
      "Frame index offset between decoded and reference",
    );
    fireEvent.change(input, { target: { value: "-3" } });
    expect(bridge.setDebugYuvOffset).toHaveBeenLastCalledWith(-3);
    fireEvent.change(input, { target: { value: "" } });
    expect(bridge.setDebugYuvOffset).toHaveBeenCalledTimes(1);
    expect(input).toHaveValue(-3);
  });

  it("find first diff: jumps on a mismatch, stays when there is none", async () => {
    bridge.findFirstDiffFrame.mockResolvedValueOnce({
      frame_index: 4,
      total_checked: 5,
    });
    bridge.findFirstDiffFrame.mockResolvedValueOnce({
      frame_index: null,
      total_checked: 5,
    });
    const { onJump } = await mount();
    await act(async () => {
      fireEvent.click(screen.getByText("Find First Diff"));
    });
    expect(onJump).toHaveBeenCalledWith(4);
    await act(async () => {
      fireEvent.click(screen.getByText("Find First Diff"));
    });
    expect(onJump).toHaveBeenCalledTimes(1);
  });

  it("find first diff without an onJumpToFrame handler does nothing", async () => {
    bridge.findFirstDiffFrame.mockResolvedValue({
      frame_index: 2,
      total_checked: 3,
    });
    render(
      <YuvDiffProvider>
        <Loader />
        <YuvDiffPanel currentFrameIndex={0} />
      </YuvDiffProvider>,
    );
    await act(async () => {
      await load();
    });
    await act(async () => {
      fireEvent.click(screen.getByText("Find First Diff"));
    });
    expect(bridge.findFirstDiffFrame).toHaveBeenCalled();
  });

  it("crop dialog: Cancel closes it without touching the sidecar", async () => {
    await mount();
    fireEvent.click(screen.getByRole("button", { name: "Crop…" }));
    expect(screen.getByRole("dialog")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(bridge.setDebugYuvCrop).not.toHaveBeenCalled();
  });
});

describe("YuvDiffPanel — auto reload", () => {
  afterEach(() => vi.useRealTimers());

  it("refetches every 3 s while on, stops when turned off", async () => {
    bridge.getYuvDiffMetrics.mockResolvedValue(metrics());
    await mount();
    vi.useFakeTimers();
    fireEvent.click(screen.getByText("⟳ Auto"));
    expect(screen.getByText("⟳ Live")).toBeInTheDocument();
    await act(async () => {
      vi.advanceTimersByTime(2999);
    });
    expect(bridge.getYuvDiffMetrics).not.toHaveBeenCalled();
    await act(async () => {
      vi.advanceTimersByTime(1);
    });
    expect(bridge.getYuvDiffMetrics).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByText("⟳ Live"));
    await act(async () => {
      vi.advanceTimersByTime(9000);
    });
    expect(bridge.getYuvDiffMetrics).toHaveBeenCalledTimes(1);
  });
});
