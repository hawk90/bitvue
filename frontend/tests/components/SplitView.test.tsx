/**
 * SplitView: behaviour contract of the two decoded-YUV fetches (one per stream). Must hold for
 * the hand-written `cancelled` effects and for the useBridgeQuery replacement (#631).
 *
 * Observed through the YUVRenderer mock: a stream's renderer only gets `render(frame)` once that
 * stream's decoded frame has landed in state, and the frame is whatever `bridgeYuvToFrame`
 * returned for the response.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, act } from "@testing-library/react";
import SplitView from "@/components/CompareWorkspace/SplitView";
import type { FrameInfo } from "@/types/video";

const h = vi.hoisted(() => ({
  getDecodedFrameYuv: vi.fn(),
  bridgeYuvToFrame: vi.fn(),
  renderers: [] as { render: ReturnType<typeof vi.fn> }[],
}));

vi.mock("@/services/electronBridgeService", () => ({
  getDecodedFrameYuv: h.getDecodedFrameYuv,
  bridgeYuvToFrame: h.bridgeYuvToFrame,
}));
vi.mock("@/utils/yuvRenderer", () => ({
  YUVRenderer: class {
    render = vi.fn();
    constructor() {
      h.renderers.push(this);
    }
  },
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

const fakeCtx = new Proxy(
  {},
  { get: () => () => undefined, set: () => true },
) as unknown as CanvasRenderingContext2D;

let getContextSpy: ReturnType<typeof vi.spyOn>;

function setup(ui: React.ReactElement) {
  const result = render(ui);
  // Renderers are created lazily during the first render: [0] = A, [1] = B.
  return { ...result, A: h.renderers[0], B: h.renderers[1] };
}

const props = {
  framesA: frames(3),
  framesB: frames(3),
  currentFrameA: 1,
  currentFrameB: 2,
  orientation: "vertical" as const,
};

beforeEach(() => {
  h.getDecodedFrameYuv.mockReset();
  h.bridgeYuvToFrame.mockReset();
  h.renderers.length = 0;
  h.bridgeYuvToFrame.mockImplementation((d: { tag: string }) => ({
    tag: d.tag,
    width: 8,
    height: 8,
  }));
  getContextSpy = vi
    .spyOn(HTMLCanvasElement.prototype, "getContext")
    .mockReturnValue(fakeCtx as never);
});

afterEach(() => getContextSpy.mockRestore());

const renderedTags = (r: { render: ReturnType<typeof vi.fn> }) =>
  r.render.mock.calls.map((c) => (c[0] as { tag: string }).tag);

describe("SplitView decoded-frame fetches", () => {
  it("fetches each stream's own frame and renders it", async () => {
    h.getDecodedFrameYuv.mockImplementation(
      async (stream: string, idx: number) => ({ tag: `${stream}${idx}` }),
    );
    const { A, B } = setup(<SplitView {...props} />);
    await act(async () => {});
    expect(h.getDecodedFrameYuv).toHaveBeenCalledWith("A", 1);
    expect(h.getDecodedFrameYuv).toHaveBeenCalledWith("B", 2);
    expect(renderedTags(A)).toContain("A1");
    expect(renderedTags(B)).toContain("B2");
  });

  it("does not fetch for a stream whose frame does not exist", async () => {
    h.getDecodedFrameYuv.mockImplementation(
      async (stream: string, idx: number) => ({ tag: `${stream}${idx}` }),
    );
    setup(<SplitView {...props} currentFrameB={9} />);
    await act(async () => {});
    expect(h.getDecodedFrameYuv).toHaveBeenCalledTimes(1);
    expect(h.getDecodedFrameYuv).toHaveBeenCalledWith("A", 1);
  });

  it("re-fetches only the stream whose frame index changed", async () => {
    h.getDecodedFrameYuv.mockImplementation(
      async (stream: string, idx: number) => ({ tag: `${stream}${idx}` }),
    );
    const { rerender } = setup(<SplitView {...props} />);
    await act(async () => {});
    h.getDecodedFrameYuv.mockClear();
    rerender(<SplitView {...props} currentFrameA={0} />);
    await act(async () => {});
    expect(h.getDecodedFrameYuv).toHaveBeenCalledTimes(1);
    expect(h.getDecodedFrameYuv).toHaveBeenCalledWith("A", 0);
  });

  it("ignores a stale response for stream A after its frame changed", async () => {
    const first = deferred<{ tag: string }>();
    h.getDecodedFrameYuv.mockImplementation((stream: string, idx: number) =>
      stream === "A" && idx === 1
        ? first.promise
        : Promise.resolve({ tag: `${stream}${idx}` }),
    );
    const { rerender, A } = setup(<SplitView {...props} />);
    rerender(<SplitView {...props} currentFrameA={0} />);
    await act(async () => {});
    await act(async () => first.resolve({ tag: "A1" }));
    expect(renderedTags(A)).toContain("A0");
    expect(renderedTags(A)).not.toContain("A1");
  });

  it("failure clears the stream's frame (previous one is no longer drawn)", async () => {
    h.getDecodedFrameYuv.mockImplementation(
      async (stream: string, idx: number) => {
        if (stream === "B" && idx === 0) throw new Error("decode failed");
        return { tag: `${stream}${idx}` };
      },
    );
    const { rerender, B } = setup(<SplitView {...props} />);
    await act(async () => {});
    expect(renderedTags(B)).toContain("B2");
    B.render.mockClear();
    rerender(<SplitView {...props} currentFrameB={0} />);
    await act(async () => {});
    // After the failure yuvB is null: B's renderer is not asked to draw anything more.
    expect(renderedTags(B)).not.toContain("B0");
    // Force a composite pass: with yuvB cleared, B's renderer must not draw the old frame.
    B.render.mockClear();
    rerender(
      <SplitView {...props} currentFrameB={0} orientation="horizontal" />,
    );
    await act(async () => {});
    expect(B.render).not.toHaveBeenCalled();
  });

  it("clears the stream's frame when its frame data disappears", async () => {
    h.getDecodedFrameYuv.mockImplementation(
      async (stream: string, idx: number) => ({ tag: `${stream}${idx}` }),
    );
    const { rerender, B } = setup(<SplitView {...props} />);
    await act(async () => {});
    B.render.mockClear();
    rerender(<SplitView {...props} currentFrameB={9} />);
    await act(async () => {});
    expect(B.render).not.toHaveBeenCalled();
  });

  it("does not update after unmount", async () => {
    const d = deferred<{ tag: string }>();
    h.getDecodedFrameYuv.mockReturnValue(d.promise);
    const errSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    const { unmount, A } = setup(<SplitView {...props} />);
    unmount();
    await act(async () => d.resolve({ tag: "late" }));
    expect(A.render).not.toHaveBeenCalled();
    expect(h.bridgeYuvToFrame).not.toHaveBeenCalled();
    expect(errSpy).not.toHaveBeenCalled();
    errSpy.mockRestore();
  });
});

describe("SplitView stream labels (#706)", () => {
  it("shows each stream's 0-based frame index over its frame count", async () => {
    h.getDecodedFrameYuv.mockResolvedValue({ tag: "x" });
    const { container } = setup(
      <SplitView {...props} currentFrameA={0} currentFrameB={2} />,
    );
    await act(async () => {});
    expect(container.querySelector(".split-view-label-a")?.textContent).toBe(
      "A: 0 / 3",
    );
    expect(container.querySelector(".split-view-label-b")?.textContent).toBe(
      "B: 2 / 3",
    );
  });
});
