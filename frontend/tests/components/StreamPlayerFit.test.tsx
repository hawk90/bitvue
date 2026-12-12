/**
 * StreamPlayer fits its picture to its own area (#969): at a fixed zoom 1 the compare players at
 * 900x600 (three columns) were narrower than a 320x240 picture and cut both sides. VideoCanvas is
 * stubbed to attach the `containerRef` it receives to a box of a chosen size and to show `zoom`.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, screen, act } from "@testing-library/react";
import type { RefObject } from "react";
import StreamPlayer from "@/components/CompareWorkspace/StreamPlayer";
import type { FrameInfo } from "@/types/video";

const h = vi.hoisted(() => ({
  getDecodedFrameYuv: vi.fn(),
  bridgeYuvToFrame: vi.fn(),
  area: { width: 300, height: 246 },
}));

vi.mock("@/services/electronBridgeService", () => ({
  getDecodedFrameYuv: h.getDecodedFrameYuv,
  bridgeYuvToFrame: h.bridgeYuvToFrame,
}));
vi.mock("@/components/panels/YuvViewerPanel/VideoCanvas", () => ({
  VideoCanvas: ({
    zoom,
    containerRef,
  }: {
    zoom: number;
    containerRef?: RefObject<HTMLDivElement | null>;
  }) => (
    <div
      data-testid="canvas"
      ref={(el) => {
        if (el) {
          Object.defineProperty(el, "clientWidth", {
            configurable: true,
            get: () => h.area.width,
          });
          Object.defineProperty(el, "clientHeight", {
            configurable: true,
            get: () => h.area.height,
          });
        }
        if (containerRef) containerRef.current = el;
      }}
    >
      {zoom.toFixed(4)}
    </div>
  ),
}));
vi.mock("@/components/panels/YuvViewerPanel/FrameNavigationControls", () => ({
  FrameNavigationControls: () => null,
}));

const FRAMES = [{ frame_index: 0, frame_type: "I", size: 1 } as FrameInfo];
const resizeCallbacks: (() => void)[] = [];
const savedResizeObserver = globalThis.ResizeObserver;

beforeEach(() => {
  h.area.width = 300;
  h.area.height = 246;
  resizeCallbacks.length = 0;
  globalThis.ResizeObserver = class {
    constructor(cb: () => void) {
      resizeCallbacks.push(cb);
    }
    observe() {}
    unobserve() {}
    disconnect() {}
  } as unknown as typeof ResizeObserver;
  h.getDecodedFrameYuv.mockResolvedValue({});
  h.bridgeYuvToFrame.mockReturnValue({ width: 320, height: 240 });
});

afterEach(() => {
  globalThis.ResizeObserver = savedResizeObserver;
});

const zoomShown = () => Number(screen.getByTestId("canvas").textContent);

describe("StreamPlayer fit-to-area (#969)", () => {
  it("draws the decoded picture at the zoom that fits the player area", async () => {
    render(
      <StreamPlayer
        frames={FRAMES}
        currentFrame={0}
        onFrameChange={() => {}}
        streamLabel="A"
      />,
    );
    await act(async () => {});
    // 300x246 cell, 320x240 picture: width-bound.
    expect(zoomShown()).toBeCloseTo(300 / 320, 4);
  });

  it("refits when the player area changes size", async () => {
    render(
      <StreamPlayer
        frames={FRAMES}
        currentFrame={0}
        onFrameChange={() => {}}
        streamLabel="B"
      />,
    );
    await act(async () => {});
    h.area.width = 426;
    h.area.height = 518;
    act(() => resizeCallbacks.forEach((cb) => cb()));
    expect(zoomShown()).toBeCloseTo(426 / 320, 4);
  });

  it("fits the canvas fallback size before the decode lands", () => {
    h.getDecodedFrameYuv.mockReturnValue(new Promise(() => {}));
    render(
      <StreamPlayer
        frames={FRAMES}
        currentFrame={0}
        onFrameChange={() => {}}
        streamLabel="A"
      />,
    );
    // VideoCanvas's own 640x360 fallback: 300/640.
    expect(zoomShown()).toBeCloseTo(300 / 640, 4);
  });
});
