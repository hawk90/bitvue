/**
 * StreamPlayer: behaviour contract of the decoded-YUV fetch for its current frame. Must hold for
 * the hand-written `cancelled` effect and for the useBridgeQuery replacement (#631). VideoCanvas
 * is stubbed to expose the `yuvData` prop it receives.
 */
import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, act } from "@testing-library/react";
import StreamPlayer from "@/components/CompareWorkspace/StreamPlayer";
import type { FrameInfo } from "@/types/video";

const h = vi.hoisted(() => ({
  getDecodedFrameYuv: vi.fn(),
  bridgeYuvToFrame: vi.fn(),
}));

vi.mock("@/services/electronBridgeService", () => ({
  getDecodedFrameYuv: h.getDecodedFrameYuv,
  bridgeYuvToFrame: h.bridgeYuvToFrame,
}));
vi.mock("@/components/panels/YuvViewerPanel/VideoCanvas", () => ({
  VideoCanvas: ({ yuvData }: { yuvData?: { tag: string } }) => (
    <div data-testid="canvas">{yuvData ? yuvData.tag : "none"}</div>
  ),
}));
vi.mock("@/components/panels/YuvViewerPanel/FrameNavigationControls", () => ({
  FrameNavigationControls: () => null,
}));

function frames(n: number): FrameInfo[] {
  return Array.from(
    { length: n },
    (_, i) => ({ frame_index: i, frame_type: "P", size: 1 }) as FrameInfo,
  );
}

function deferred<T>() {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

const FRAMES = frames(3);
const canvasText = () => screen.getByTestId("canvas").textContent;

function ui(currentFrame: number, streamLabel: "A" | "B" = "A") {
  return (
    <StreamPlayer
      frames={FRAMES}
      currentFrame={currentFrame}
      onFrameChange={() => {}}
      streamLabel={streamLabel}
    />
  );
}

beforeEach(() => {
  h.getDecodedFrameYuv.mockReset();
  h.bridgeYuvToFrame.mockReset();
  h.bridgeYuvToFrame.mockImplementation((d: { tag: string }) => ({
    tag: d.tag,
  }));
  h.getDecodedFrameYuv.mockImplementation(
    async (stream: string, idx: number) => ({ tag: `${stream}${idx}` }),
  );
});

describe("StreamPlayer decoded-frame fetch", () => {
  it("fetches the stream's current frame and hands it to the canvas", async () => {
    render(ui(1, "B"));
    expect(canvasText()).toBe("none");
    await act(async () => {});
    expect(h.getDecodedFrameYuv).toHaveBeenCalledWith("B", 1);
    expect(canvasText()).toBe("B1");
  });

  it("does not fetch when the frame does not exist", async () => {
    render(ui(9));
    await act(async () => {});
    expect(h.getDecodedFrameYuv).not.toHaveBeenCalled();
    expect(screen.getByText("No frame data")).toBeInTheDocument();
  });

  it("re-fetches when the frame index or stream label changes", async () => {
    const { rerender } = render(ui(0));
    await act(async () => {});
    rerender(ui(1));
    await act(async () => {});
    expect(h.getDecodedFrameYuv).toHaveBeenLastCalledWith("A", 1);
    rerender(ui(1, "B"));
    await act(async () => {});
    expect(h.getDecodedFrameYuv).toHaveBeenLastCalledWith("B", 1);
    expect(h.getDecodedFrameYuv).toHaveBeenCalledTimes(3);
    expect(canvasText()).toBe("B1");
  });

  it("keeps showing the previous frame while the next one is loading", async () => {
    const { rerender } = render(ui(0));
    await act(async () => {});
    h.getDecodedFrameYuv.mockReturnValueOnce(new Promise(() => {}));
    rerender(ui(1));
    expect(canvasText()).toBe("A0");
  });

  it("ignores a stale response that resolves after the frame changed", async () => {
    const first = deferred<{ tag: string }>();
    h.getDecodedFrameYuv.mockReturnValueOnce(first.promise);
    const { rerender } = render(ui(0));
    rerender(ui(1));
    await act(async () => {});
    expect(canvasText()).toBe("A1");
    await act(async () => first.resolve({ tag: "A0" }));
    expect(canvasText()).toBe("A1");
  });

  it("clears the frame when the current request fails", async () => {
    const { rerender } = render(ui(0));
    await act(async () => {});
    expect(canvasText()).toBe("A0");
    h.getDecodedFrameYuv.mockImplementationOnce(() =>
      Promise.reject(new Error("decode failed")),
    );
    rerender(ui(1));
    await act(async () => {});
    expect(canvasText()).toBe("none");
  });

  it("does not update after unmount", async () => {
    const d = deferred<{ tag: string }>();
    h.getDecodedFrameYuv.mockReturnValueOnce(d.promise);
    const errSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    const { unmount } = render(ui(0));
    unmount();
    await act(async () => d.resolve({ tag: "late" }));
    expect(h.bridgeYuvToFrame).not.toHaveBeenCalled();
    expect(errSpy).not.toHaveBeenCalled();
    errSpy.mockRestore();
  });
});

describe("StreamPlayer frame label (#706)", () => {
  it.each([
    [0, "A", "A: 0 / 3"],
    [2, "B", "B: 2 / 3"],
  ] as const)(
    "frame %i of stream %s reads %j (0-based, same as the filmstrip)",
    async (currentFrame, label, text) => {
      const { container } = render(ui(currentFrame, label));
      await act(async () => {});
      expect(container.querySelector(".frame-number")?.textContent).toBe(text);
    },
  );
});

describe("StreamPlayer frame-type badge class (#611)", () => {
  it.each([
    ["KEY", "frame-i"],
    ["INTER", "frame-p"],
    ["B", "frame-b"],
    ["SW", "frame-switch"],
    ["?", "frame-unknown"],
  ])(
    "%s gets the kind class %s (so --frame-color is set)",
    async (type, cls) => {
      const { container } = render(
        <StreamPlayer
          frames={[{ frame_index: 0, frame_type: type, size: 1 } as FrameInfo]}
          currentFrame={0}
          onFrameChange={() => {}}
          streamLabel="A"
        />,
      );
      await act(async () => {});
      const badge = container.querySelector(".frame-overlay .frame-type");
      expect(badge?.className).toBe(`frame-type ${cls}`);
    },
  );
});
