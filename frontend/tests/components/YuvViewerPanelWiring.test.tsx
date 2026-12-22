/* eslint-disable @typescript-eslint/no-explicit-any */
/**
 * YuvViewerPanel wiring pinned before the #650 split: the props each child view receives, the
 * frame / analysis / debug-YUV loads, decode cancellation, the context menu, looping playback and
 * the analysis provenance shown in the status bar. The children are mocked to record their props.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { renderToString } from "react-dom/server";
import { YuvViewerPanel } from "@/components/panels/YuvViewerPanel";
import { useMode } from "@/contexts/ModeContext";
import { useFrameData } from "@/contexts/FrameDataContext";
import { useCanvasInteraction } from "@/hooks/useCanvasInteraction";
import { useSelection } from "@/contexts/SelectionContext";
import { useYuvDiff } from "@/contexts/YuvDiffContext";
import { useAv1Features } from "@/hooks/useAv1Features";
import {
  getContextMenuItems,
  getDebugYuvFrame,
  getDecodedFrameYuvCancellable,
  getFrameAnalysis,
} from "@/services/electronBridgeService";

const seen = vi.hoisted(() => ({
  props: {} as Record<string, any>,
}));
function recorder(name: string) {
  return function Recorded(props: any) {
    seen.props[name] = props;
    return <div data-testid={name} />;
  };
}

vi.mock("@/components/panels/YuvViewerPanel/VideoCanvas", () => ({
  VideoCanvas: (props: any) => {
    seen.props.VideoCanvas = props;
    return (
      <div
        data-testid="VideoCanvas"
        ref={props.containerRef}
        className="yuv-canvas-container"
        onContextMenu={props.onContextMenu}
      />
    );
  },
}));
vi.mock("@/components/Player/views/DeblockingView", () => ({
  DeblockingView: (p: any) => recorder("DeblockingView")(p),
}));
vi.mock("@/components/Player/views/ResidualsView", () => ({
  ResidualsView: (p: any) => recorder("ResidualsView")(p),
}));
vi.mock("@/components/Player/views/AV1FeaturesView", () => ({
  AV1FeaturesView: (p: any) => recorder("AV1FeaturesView")(p),
}));
vi.mock("@/components/panels/YuvViewerPanel/StatusBar", () => ({
  StatusBar: (p: any) => recorder("StatusBar")(p),
}));
vi.mock("@/components/panels/YuvViewerPanel/ModeSelector", () => ({
  ModeSelector: (p: any) => recorder("ModeSelector")(p),
  CodecBadge: (p: any) => recorder("CodecBadge")(p),
}));
vi.mock("@/components/panels/YuvViewerPanel/OverlayToggleBar", () => ({
  OverlayToggleBar: (p: any) => recorder("OverlayToggleBar")(p),
}));
vi.mock("@/components/panels/YuvViewerPanel/ZoomControls", () => ({
  ZoomControls: (p: any) => recorder("ZoomControls")(p),
}));
vi.mock("@/components/panels/YuvViewerPanel/PlaybackControls", () => ({
  PlaybackControls: (p: any) => recorder("PlaybackControls")(p),
}));
vi.mock("@/components/panels/YuvViewerPanel/FrameNavigationControls", () => ({
  FrameNavigationControls: (p: any) => recorder("FrameNavigationControls")(p),
}));

vi.mock("@/contexts/ModeContext");
vi.mock("@/contexts/FrameDataContext", () => ({ useFrameData: vi.fn() }));
vi.mock("@/hooks/useCanvasInteraction");
vi.mock("@/hooks/useAv1Features", () => ({ useAv1Features: vi.fn() }));
const exportEvidence = vi.hoisted(() => vi.fn());
vi.mock("@/hooks/useExportEvidenceBundle", () => ({
  useExportEvidenceBundle: () => exportEvidence,
}));
vi.mock("@/contexts/SelectionContext", () => ({ useSelection: vi.fn() }));
vi.mock("@/contexts/YuvDiffContext", () => ({ useYuvDiff: vi.fn() }));

vi.mock("@/services/electronBridgeService", async () => {
  const { bridgeYuvToFrame } = await vi.importActual<
    typeof import("@/services/bridge/frameDecode")
  >("@/services/bridge/frameDecode");
  return {
    getDecodedFrameYuvCancellable: vi.fn(),
    getDebugYuvFrame: vi.fn(),
    getFrameAnalysis: vi.fn(),
    getContextMenuItems: vi.fn(),
    bridgeYuvToFrame,
  };
});

const yuvWire = (w: number, h: number) => ({
  bytes: new Uint8Array(w * h + (w * h) / 2),
  yLen: w * h,
  uLen: (w * h) / 4,
  vLen: (w * h) / 4,
  width: w,
  height: h,
  yStride: w,
  uStride: w / 2,
  vStride: w / 2,
  chromaSubsampling: "420",
});

const frames = [
  { frame_index: 0, frame_type: "I", size: 100 },
  { frame_index: 1, frame_type: "P", size: 50 },
  { frame_index: 2, frame_type: "P", size: 60 },
];

const canvas = {
  zoom: 1.5,
  pan: { x: 3, y: 4 },
  isDragging: true,
  zoomIn: vi.fn(),
  zoomOut: vi.fn(),
  resetZoom: vi.fn(),
  setZoom: vi.fn(),
  setPan: vi.fn(),
  handlers: {
    onWheel: vi.fn(),
    onMouseDown: vi.fn(),
    onMouseMove: vi.fn(),
    onMouseUp: vi.fn(),
  },
};

let setFrames: ReturnType<typeof vi.fn>;
let setSpatialBlockSelection: ReturnType<typeof vi.fn>;
let cancel: ReturnType<typeof vi.fn>;
const av1Features = { cdef: "x" };
const modes = [{ fKey: 1, mode: "coding-flow", label: "CF", description: "" }];
const overlays = [
  {
    fKey: null,
    mode: "qp-map",
    label: "QP",
    description: "",
    isInfoOverlay: true,
  },
];
const activeOverlays = new Set(["qp-map"]);
const toggleOverlay = vi.fn();
const setMode = vi.fn();

function mode(currentMode: string) {
  vi.mocked(useMode).mockReturnValue({
    currentMode,
    setMode,
    availableModes: modes,
    availableOverlays: overlays,
    activeOverlays,
    toggleOverlay,
    activeCodec: "AV1",
    handleFKey: vi.fn(() => true),
  } as any);
}

function yuvDiff(
  isLoaded: boolean,
  displayMode = "decoded",
  amplifyFactor = 4,
) {
  vi.mocked(useYuvDiff).mockReturnValue({
    isLoaded,
    displayMode,
    amplifyFactor,
  } as any);
}

beforeEach(() => {
  vi.clearAllMocks();
  seen.props = {};
  setFrames = vi.fn();
  setSpatialBlockSelection = vi.fn();
  cancel = vi.fn();
  mode("coding-flow");
  yuvDiff(false);
  vi.mocked(useFrameData).mockReturnValue({ frames, setFrames } as any);
  vi.mocked(useCanvasInteraction).mockReturnValue(canvas as any);
  vi.mocked(useAv1Features).mockReturnValue({ av1Features } as any);
  vi.mocked(useSelection).mockReturnValue({
    selection: null,
    setSpatialBlockSelection,
  } as any);
  vi.mocked(getDecodedFrameYuvCancellable).mockImplementation(() => ({
    promise: Promise.resolve(yuvWire(32, 16) as any),
    cancel,
  }));
  vi.mocked(getFrameAnalysis).mockImplementation(
    async (i: number) =>
      ({
        frame_index: i,
        width: 32,
        height: 16,
        qp_grid: "qp",
        energy_grid: "en",
        bit_grid: "bit",
        mv_grid: "mv",
        partition_grid: "part",
        prediction_mode_grid: "pred",
        transform_grid: "tx",
        mb_type_grid: "mb",
        ref_idx_grid: "ref",
        provenance: { source: "test" },
        extra: "not merged",
      }) as any,
  );
  vi.mocked(getDebugYuvFrame).mockResolvedValue(yuvWire(8, 8) as any);
  vi.mocked(getContextMenuItems).mockResolvedValue([
    {
      id: "e",
      label: "Export",
      command: "Export.EvidenceBundle",
      enabled: true,
    },
    { id: "c", label: "Copy", command: "Copy.Selection", enabled: true },
  ] as any);
});

async function renderPanel(
  props: Partial<React.ComponentProps<typeof YuvViewerPanel>> = {},
) {
  const onFrameChange = vi.fn();
  let r!: ReturnType<typeof render>;
  await act(async () => {
    r = render(
      <YuvViewerPanel
        currentFrameIndex={1}
        totalFrames={3}
        onFrameChange={onFrameChange}
        {...props}
      />,
    );
  });
  return { ...r, onFrameChange };
}

describe("YuvViewerPanel child props (#650)", () => {
  it("VideoCanvas gets the decoded frame, mode, zoom/pan, handlers, overlays and AV1 features", async () => {
    await renderPanel();
    const p = seen.props.VideoCanvas;
    expect(p.frameImage).toBeNull();
    expect(p.currentFrameIndex).toBe(1);
    expect(p.currentFrame).toBe(frames[1]);
    expect(p.currentMode).toBe("coding-flow");
    expect(p.zoom).toBe(1.5);
    expect(p.pan).toEqual({ x: 3, y: 4 });
    expect(p.isDragging).toBe(true);
    expect(p.onMouseDown).toBe(canvas.handlers.onMouseDown);
    expect(p.onMouseMove).toBe(canvas.handlers.onMouseMove);
    expect(p.onMouseUp).toBe(canvas.handlers.onMouseUp);
    expect(p.yuvData).toMatchObject({ width: 32, height: 16 });
    expect(p.activeOverlays).toBe(activeOverlays);
    expect(p.av1Features).toBe(av1Features);
    expect(p.colorspace).toBe("BT709");
    expect(p.channelMode).toBe("all");
    expect(vi.mocked(useAv1Features)).toHaveBeenLastCalledWith(
      1,
      "AV1",
      "coding-flow",
    );
  });

  it("a plain wheel forwards to the canvas handler", async () => {
    await renderPanel();
    const e = { ctrlKey: false, metaKey: false } as any;
    seen.props.VideoCanvas.onWheel(e);
    expect(canvas.handlers.onWheel).toHaveBeenCalledWith(e);
  });

  it("clicking a block selects it for the current frame in the main view", async () => {
    await renderPanel({ currentFrameIndex: 2 });
    const block = { x: 1, y: 2, w: 8, h: 8 };
    act(() => seen.props.VideoCanvas.onSpatialBlockClick(block));
    expect(setSpatialBlockSelection).toHaveBeenCalledWith(block, 2, "main");
  });

  it("toolbar children get the mode, overlay, zoom and playback state", async () => {
    const { onFrameChange } = await renderPanel();
    expect(seen.props.CodecBadge.codec).toBe("AV1");
    expect(seen.props.ModeSelector).toMatchObject({
      currentMode: "coding-flow",
      onModeChange: setMode,
      availableModes: modes,
    });
    expect(seen.props.OverlayToggleBar).toMatchObject({
      availableOverlays: overlays,
      activeOverlays,
      onToggle: toggleOverlay,
    });
    expect(seen.props.ZoomControls.zoom).toBe(1.5);
    expect(seen.props.PlaybackControls).toMatchObject({
      isPlaying: false,
      playbackSpeed: 1,
    });
    const nav = seen.props.FrameNavigationControls;
    expect(nav).toMatchObject({ currentFrameIndex: 1, totalFrames: 3 });
    expect(nav.onFrameChange).toBe(onFrameChange);
    act(() => nav.onFirstFrame());
    act(() => nav.onPrevFrame());
    act(() => nav.onNextFrame());
    act(() => nav.onLastFrame());
    expect(onFrameChange.mock.calls).toEqual([[0], [0], [2], [2]]);
  });

  it("zoom buttons call the canvas zoom", async () => {
    await renderPanel();
    const z = seen.props.ZoomControls;
    act(() => z.onZoomIn());
    act(() => z.onZoomOut());
    act(() => z.onResetZoom());
    expect(canvas.zoomIn).toHaveBeenCalledTimes(1);
    expect(canvas.zoomOut).toHaveBeenCalledTimes(1);
    expect(canvas.resetZoom).toHaveBeenCalledTimes(1);
  });

  it("status bar: frame, mode, zoom, playback and the shown frame's provenance", async () => {
    await renderPanel();
    expect(seen.props.StatusBar).toMatchObject({
      currentFrameIndex: 1,
      totalFrames: 3,
      currentMode: "coding-flow",
      zoom: 1.5,
      isPlaying: false,
      playbackSpeed: 1,
      availableModes: modes,
      analysisProvenance: { source: "test" },
    });
  });

  it("status bar hides a stale frame's provenance", async () => {
    vi.mocked(getFrameAnalysis).mockResolvedValue({
      frame_index: 0,
      provenance: { source: "old" },
    } as any);
    await renderPanel();
    expect(seen.props.StatusBar.analysisProvenance).toBeUndefined();
  });

  it.each([
    ["loop-filter", "DeblockingView"],
    ["deblocking", "DeblockingView"],
    ["residuals", "ResidualsView"],
    ["av1-features", "AV1FeaturesView"],
  ])("mode %s shows %s with the decoded size", async (m, view) => {
    mode(m);
    const { container } = await renderPanel();
    expect(screen.queryByTestId("VideoCanvas")).toBeNull();
    expect(screen.getByTestId(view).parentElement!.className).toBe(
      "yuv-analysis-view-container",
    );
    const p = seen.props[view];
    expect(p).toMatchObject({
      frame: frames[1],
      width: 32,
      height: 16,
      zoom: 1.5,
    });
    expect(p.containerRef).toHaveProperty("current");
    if (view === "DeblockingView") {
      expect(p.codec).toBe("AV1");
      expect(p.colorspace).toBe("BT709");
      expect(p.yuvData).toMatchObject({ width: 32 });
    }
    expect(container.querySelector(".yuv-placeholder-overlay")).toBeNull();
  });

  it("analysis views fall back to 1920x1080 before a frame decodes", async () => {
    mode("residuals");
    vi.mocked(getDecodedFrameYuvCancellable).mockImplementation(() => ({
      promise: new Promise(() => {}),
      cancel,
    }));
    await renderPanel();
    expect(seen.props.ResidualsView).toMatchObject({
      width: 1920,
      height: 1080,
    });
  });
});

describe("YuvViewerPanel loads (#650)", () => {
  it("decodes stream A at the current frame and merges the analysis grids into frames", async () => {
    await renderPanel({ currentFrameIndex: 2 });
    expect(getDecodedFrameYuvCancellable).toHaveBeenCalledWith("A", 2);
    expect(getFrameAnalysis).toHaveBeenCalledWith(2);
    expect(getDebugYuvFrame).not.toHaveBeenCalled();
    const updater = setFrames.mock.calls[0][0];
    const next = updater(frames);
    expect(next).not.toBe(frames);
    expect(next[0]).toBe(frames[0]);
    expect(next[2]).toEqual({
      ...frames[2],
      qp_grid: "qp",
      energy_grid: "en",
      bit_grid: "bit",
      mv_grid: "mv",
      partition_grid: "part",
      prediction_mode_grid: "pred",
      transform_grid: "tx",
      mb_type_grid: "mb",
      ref_idx_grid: "ref",
      width: 32,
      height: 16,
    });
    // out-of-range index: frames copied unchanged
    expect(updater([frames[0]])).toEqual([frames[0]]);
  });

  it("a frame change cancels the decode in flight and loads the new frame", async () => {
    vi.mocked(getDecodedFrameYuvCancellable).mockImplementation(() => ({
      promise: new Promise(() => {}),
      cancel,
    }));
    const r = await renderPanel();
    expect(cancel).not.toHaveBeenCalled();
    await act(async () => {
      r.rerender(
        <YuvViewerPanel
          currentFrameIndex={2}
          totalFrames={3}
          onFrameChange={r.onFrameChange}
        />,
      );
    });
    expect(cancel).toHaveBeenCalledTimes(1);
    expect(getDecodedFrameYuvCancellable).toHaveBeenLastCalledWith("A", 2);
    r.unmount();
    expect(cancel).toHaveBeenCalledTimes(2);
  });

  it("with a debug YUV loaded, frames come from it (amplified passes its factor)", async () => {
    yuvDiff(true, "amplified", 8);
    await renderPanel();
    expect(getDebugYuvFrame).toHaveBeenCalledWith(1, "amplified", 8);
    expect(getDecodedFrameYuvCancellable).not.toHaveBeenCalled();
    expect(seen.props.VideoCanvas.yuvData).toMatchObject({
      width: 8,
      height: 8,
    });
  });

  it("a new amplify factor loads the frame again with it", async () => {
    yuvDiff(true, "amplified", 8);
    const r = await renderPanel();
    yuvDiff(true, "amplified", 16);
    await act(async () => {
      r.rerender(
        <YuvViewerPanel
          currentFrameIndex={1}
          totalFrames={4} // a new prop, so the memo panel renders again
          onFrameChange={r.onFrameChange}
        />,
      );
    });
    expect(getDebugYuvFrame).toHaveBeenLastCalledWith(1, "amplified", 16);
  });

  it("first paint, before any load starts: the no-frame placeholder", () => {
    const html = renderToString(
      <YuvViewerPanel
        currentFrameIndex={1}
        totalFrames={3}
        onFrameChange={vi.fn()}
      />,
    );
    expect(html).toContain("yuv-placeholder-overlay");
    expect(html).toContain("No frame loaded");
    expect(html).not.toContain("yuv-loading-overlay");
  });

  it("debug YUV in another display mode passes no factor", async () => {
    yuvDiff(true, "diff", 8);
    await renderPanel();
    expect(getDebugYuvFrame).toHaveBeenCalledWith(1, "diff", undefined);
  });

  it("a failed load shows the error, Retry loads again", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    vi.mocked(getDecodedFrameYuvCancellable).mockImplementation(() => ({
      promise: Promise.reject(new Error("x")),
      cancel,
    }));
    await renderPanel();
    expect(
      screen.getByText("Failed to load frame — check console for details"),
    ).toBeInTheDocument();
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: /Retry/ }));
    });
    expect(getDecodedFrameYuvCancellable).toHaveBeenCalledTimes(2);
    expect(getFrameAnalysis).toHaveBeenCalledTimes(2);
  });
});

describe("YuvViewerPanel context menu (#650)", () => {
  it("asks for Player items with the selection state, at the click position", async () => {
    vi.mocked(useSelection).mockReturnValue({
      selection: { frame: { frameIndex: 0 }, bitRange: { start: 0, end: 8 } },
      setSpatialBlockSelection,
    } as any);
    await renderPanel();
    await act(async () => {
      fireEvent.contextMenu(screen.getByTestId("VideoCanvas"), {
        clientX: 40,
        clientY: 50,
      });
    });
    expect(getContextMenuItems).toHaveBeenCalledWith("Player", true, true);
    const menu = screen.getByRole("menu");
    expect(menu.style.left).toBe("40px");
    expect(menu.style.top).toBe("50px");
  });

  it("no selection: hasSelection/hasByteRange false; Export runs the evidence export", async () => {
    await renderPanel();
    await act(async () => {
      fireEvent.contextMenu(screen.getByTestId("VideoCanvas"));
    });
    expect(getContextMenuItems).toHaveBeenCalledWith("Player", false, false);
    fireEvent.click(screen.getByRole("menuitem", { name: "Export" }));
    expect(exportEvidence).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("a frame selection without a byte range: hasSelection only", async () => {
    vi.mocked(useSelection).mockReturnValue({
      selection: { frame: { frameIndex: 0 } },
      setSpatialBlockSelection,
    } as any);
    await renderPanel();
    await act(async () => {
      fireEvent.contextMenu(screen.getByTestId("VideoCanvas"));
    });
    expect(getContextMenuItems).toHaveBeenCalledWith("Player", true, false);
  });

  it("a failed item fetch shows no menu", async () => {
    vi.mocked(getContextMenuItems).mockRejectedValue(new Error("x"));
    await renderPanel();
    await act(async () => {
      fireEvent.contextMenu(screen.getByTestId("VideoCanvas"));
    });
    expect(screen.queryByRole("menu")).toBeNull();
  });
});

describe("YuvViewerPanel playback (#650)", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("plays forward at the speed's interval; loop wraps to frame 0", async () => {
    const r = await renderPanel({ currentFrameIndex: 2 });
    act(() => seen.props.PlaybackControls.onSpeedChange(2));
    act(() => {
      window.dispatchEvent(new CustomEvent("menu-loop-playback"));
    });
    act(() => seen.props.PlaybackControls.onTogglePlay());
    expect(seen.props.PlaybackControls.isPlaying).toBe(true);
    expect(seen.props.StatusBar).toMatchObject({
      isPlaying: true,
      playbackSpeed: 2,
    });
    act(() => vi.advanceTimersByTime(499));
    expect(r.onFrameChange).not.toHaveBeenCalled();
    act(() => vi.advanceTimersByTime(1));
    expect(r.onFrameChange).toHaveBeenCalledWith(0);
  });

  it("turning loop on while playing at the last frame wraps instead of stopping", async () => {
    const r = await renderPanel({ currentFrameIndex: 2 });
    act(() => seen.props.PlaybackControls.onTogglePlay());
    act(() => vi.advanceTimersByTime(500));
    act(() => {
      window.dispatchEvent(new CustomEvent("menu-loop-playback"));
    });
    act(() => vi.advanceTimersByTime(1000));
    expect(r.onFrameChange).toHaveBeenCalledWith(0);
    expect(seen.props.PlaybackControls.isPlaying).toBe(true);
  });

  it("without loop, playback stops at the last frame", async () => {
    const r = await renderPanel({ currentFrameIndex: 2 });
    act(() => seen.props.PlaybackControls.onTogglePlay());
    act(() => vi.advanceTimersByTime(1000));
    expect(r.onFrameChange).not.toHaveBeenCalled();
    expect(seen.props.PlaybackControls.isPlaying).toBe(false);
  });

  it("mid-stream playback advances one frame per tick", async () => {
    const r = await renderPanel({ currentFrameIndex: 0 });
    act(() => seen.props.PlaybackControls.onTogglePlay());
    act(() => vi.advanceTimersByTime(999));
    expect(r.onFrameChange).not.toHaveBeenCalled();
    act(() => vi.advanceTimersByTime(1));
    expect(r.onFrameChange).toHaveBeenCalledWith(1);
  });

  it("Space toggles playback, F-keys go to handleFKey", async () => {
    await renderPanel();
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: " " }));
    });
    expect(seen.props.PlaybackControls.isPlaying).toBe(true);
    const ev = new KeyboardEvent("keydown", { key: "F6", cancelable: true });
    act(() => {
      window.dispatchEvent(ev);
    });
    expect(
      vi.mocked(useMode).mock.results.at(-1)!.value.handleFKey,
    ).toHaveBeenCalledWith(6);
    expect(ev.defaultPrevented).toBe(true);
  });
});

// A codec this build cannot decode (H.264): no picture is requested, the overlays are drawn on
// a blank canvas of the frame's size, and the picture area says why -- neither an error nor the
// "no frame" placeholder.
describe("YuvViewerPanel with no decoder for the codec", () => {
  function noDecoder(extra: Record<string, unknown> = {}) {
    vi.mocked(useFrameData).mockReturnValue({
      frames,
      setFrames,
      streamInfo: {
        width: 320,
        height: 240,
        codec: "avc",
        bitDepth: 8,
        frameRate: null,
        ptsQuality: null,
        decodeAvailable: false,
        ...extra,
      },
    } as any);
  }

  it("requests no picture, loads the analysis and names the codec", async () => {
    noDecoder();
    const { container } = await renderPanel();
    expect(getDecodedFrameYuvCancellable).not.toHaveBeenCalled();
    expect(getFrameAnalysis).toHaveBeenCalledWith(1);
    const notice = screen.getByRole("status");
    expect(notice).toHaveTextContent("No H.264/AVC decoder in this build");
    expect(container.querySelector(".yuv-error-overlay")).toBeNull();
    expect(container.querySelector(".yuv-placeholder-overlay")).toBeNull();
    expect(container.querySelector(".yuv-loading-overlay")).toBeNull();
    expect(screen.queryByText(/Failed to load frame/)).toBeNull();
  });

  it("an H.265 stream: no picture requested, the notice names H.265/HEVC", async () => {
    noDecoder({ codec: "hevc" });
    await renderPanel();
    expect(getDecodedFrameYuvCancellable).not.toHaveBeenCalled();
    expect(getFrameAnalysis).toHaveBeenCalledWith(1);
    expect(screen.getByRole("status")).toHaveTextContent(
      "No H.265/HEVC decoder in this build",
    );
  });

  it("an H.266 stream: no picture requested, the notice names H.266/VVC", async () => {
    noDecoder({ codec: "vvc" });
    await renderPanel();
    expect(getDecodedFrameYuvCancellable).not.toHaveBeenCalled();
    expect(getFrameAnalysis).toHaveBeenCalledWith(1);
    expect(screen.getByRole("status")).toHaveTextContent(
      "No H.266/VVC decoder in this build",
    );
  });

  it("a VP9 stream: no picture requested, the notice names VP9", async () => {
    noDecoder({ codec: "vp9" });
    await renderPanel();
    expect(getDecodedFrameYuvCancellable).not.toHaveBeenCalled();
    expect(getFrameAnalysis).toHaveBeenCalledWith(1);
    expect(screen.getByRole("status")).toHaveTextContent(
      "No VP9 decoder in this build",
    );
  });

  it("the canvas is the analysed frame's size, with no picture", async () => {
    noDecoder();
    await renderPanel();
    const p = seen.props.VideoCanvas;
    expect(p.yuvData).toBeUndefined();
    expect(p.frameImage).toBeNull();
    // the analysis of frame 1 reports 32x16
    expect(p.blankSize).toEqual({ width: 32, height: 16 });
  });

  it("before the analysis arrives the canvas takes the stream's size", async () => {
    noDecoder();
    vi.mocked(getFrameAnalysis).mockImplementation(() => new Promise(() => {}));
    await renderPanel();
    expect(seen.props.VideoCanvas.blankSize).toEqual({
      width: 320,
      height: 240,
    });
  });

  it("a decodable stream keeps decoding and shows no notice", async () => {
    noDecoder({ decodeAvailable: undefined, codec: "av1" });
    await renderPanel();
    expect(getDecodedFrameYuvCancellable).toHaveBeenCalledWith("A", 1);
    expect(seen.props.VideoCanvas.blankSize).toBeUndefined();
    expect(screen.queryByText(/decoder in this build/)).toBeNull();
  });

  it("a loaded debug YUV still supplies the pictures", async () => {
    noDecoder();
    yuvDiff(true, "decoded");
    await renderPanel();
    expect(getDebugYuvFrame).toHaveBeenCalled();
    expect(screen.queryByText(/decoder in this build/)).toBeNull();
  });

  it("the status bar names the field an H.264 field pair's overlays show", async () => {
    noDecoder();
    vi.mocked(getFrameAnalysis).mockResolvedValue({
      frame_index: 1,
      width: 32,
      height: 32,
      provenance: "verified",
      field: 0,
      fields: [
        { parity: "top", provenance: "verified" },
        { parity: "bottom", provenance: "unverified" },
      ],
    } as any);
    await renderPanel();
    expect(seen.props.StatusBar.analysisProvenance).toBe("verified");
    expect(seen.props.StatusBar.analysisField).toEqual({
      index: 0,
      count: 2,
      parity: "top",
    });
  });

  // A frame with no analysis data (an H.264 MBAFF frame): nothing is drawn over the picture --
  // no "not available" text inside a small frame, where it is cut off -- and a line in the
  // viewer's flow says why, next to the no-decoder line.
  it("a scaffold frame draws no overlay and says so in a line", async () => {
    noDecoder();
    vi.mocked(getFrameAnalysis).mockResolvedValue({
      frame_index: 1,
      width: 64,
      height: 128,
      provenance: "scaffold",
    } as any);
    const { container } = await renderPanel();
    expect(seen.props.VideoCanvas.overlaysEnabled).toBe(false);
    const line = container.querySelector(".yuv-no-analysis-notice");
    expect(line).toHaveTextContent(
      "No analysis data for frame 1 -- nothing of it was decoded, so no overlay is drawn.",
    );
    // both lines sit in the viewer's flow, not over the toolbar or the picture
    expect(line!.parentElement!.className).toBe("yuv-viewer");
    expect(
      container.querySelector(".yuv-no-decoder-notice")!.parentElement!
        .className,
    ).toBe("yuv-viewer");
  });

  it("a frame with analysis data keeps its overlays and has no such line", async () => {
    noDecoder();
    const { container } = await renderPanel();
    expect(seen.props.VideoCanvas.overlaysEnabled).toBe(true);
    expect(container.querySelector(".yuv-no-analysis-notice")).toBeNull();
  });
});
