/**
 * CompareWorkspace: behaviour contract of the aligned-B lookup for the current stream A frame
 * (re-run on frame/function change, stale answer dropped, previous answer kept while loading).
 * Must hold for the hand-written `cancelled` effect and for the useBridgeQuery replacement (#631).
 * Children are stubbed; stream B's StreamPlayer exposes the alignment props it is given.
 */
import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, act } from "@testing-library/react";
import CompareWorkspace from "@/components/CompareWorkspace/CompareWorkspace";
import { AlignmentQuality, type FrameInfo } from "@/types/video";

const h = vi.hoisted(() => ({ compare: {} as Record<string, unknown> }));

vi.mock("@/contexts/CompareContext", () => ({ useCompare: () => h.compare }));
vi.mock("@/hooks/useExportEvidenceBundle", () => ({
  useExportEvidenceBundle: () => vi.fn(),
}));
vi.mock("@/components/CompareWorkspace/CompareControls", () => ({
  default: () => null,
}));
vi.mock("@/components/CompareWorkspace/DiffOverlay", () => ({
  default: () => null,
}));
vi.mock("@/components/CompareWorkspace/SplitView", () => ({
  default: () => null,
}));
vi.mock("@/components/CompareWorkspace/StreamPlayer", () => ({
  default: (p: {
    streamLabel: string;
    alignedFrame?: number | null;
    alignmentQuality?: string;
  }) =>
    p.streamLabel === "B" ? (
      <div data-testid="b">{`${p.alignedFrame}|${p.alignmentQuality}`}</div>
    ) : null,
}));

const frames = [{ frame_index: 0, frame_type: "P", size: 1 }] as FrameInfo[];

function deferred<T>() {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

type Aligned = { bIdx: number | null; quality: AlignmentQuality | null };
const ok = (bIdx: number): Aligned => ({
  bIdx,
  quality: AlignmentQuality.Exact,
});

function ui(currentFrameA: number) {
  return (
    <CompareWorkspace
      framesA={frames}
      framesB={frames}
      currentFrameA={currentFrameA}
      currentFrameB={0}
      onFrameChangeA={() => {}}
      onFrameChangeB={() => {}}
    />
  );
}

const bText = () => screen.getByTestId("b").textContent;

beforeEach(() => {
  h.compare = {
    workspace: {
      sync_mode: "Off",
      manual_offset: 0,
      diff_enabled: false,
      disable_reason: null,
      alignment: { method: "pts", confidence: "high", gap_percentage: 0 },
      resolution_info: {
        is_compatible: true,
        stream_a: [1, 1],
        stream_b: [1, 1],
      },
    },
    setSyncMode: vi.fn(),
    setManualOffset: vi.fn(),
    getAlignedFrame: vi.fn(async (i: number) => ok(i + 100)),
    findFirstDiffFrame: vi.fn(),
    isScanningDiff: false,
  };
});

const getAligned = () => h.compare.getAlignedFrame as ReturnType<typeof vi.fn>;

describe("CompareWorkspace aligned-B lookup", () => {
  it("starts with no alignment, then shows the looked-up B frame", async () => {
    const d = deferred<Aligned>();
    getAligned().mockReturnValueOnce(d.promise);
    render(ui(3));
    expect(bText()).toBe("null|undefined");
    await act(async () => d.resolve(ok(42)));
    expect(getAligned()).toHaveBeenCalledWith(3);
    expect(bText()).toBe(`42|${AlignmentQuality.Exact}`);
  });

  it("re-runs when the stream A frame changes, not on unrelated re-render", async () => {
    const { rerender } = render(ui(1));
    await act(async () => {});
    rerender(ui(1));
    expect(getAligned()).toHaveBeenCalledTimes(1);
    rerender(ui(2));
    await act(async () => {});
    expect(getAligned()).toHaveBeenLastCalledWith(2);
    expect(bText()).toBe(`102|${AlignmentQuality.Exact}`);
  });

  it("re-runs when the context's getAlignedFrame function changes", async () => {
    const { rerender } = render(ui(1));
    await act(async () => {});
    const next = vi.fn(async () => ok(7));
    h.compare = { ...h.compare, getAlignedFrame: next };
    rerender(ui(1));
    await act(async () => {});
    expect(next).toHaveBeenCalledWith(1);
    expect(bText()).toBe(`7|${AlignmentQuality.Exact}`);
  });

  it("keeps the previous alignment while the next lookup is pending", async () => {
    const { rerender } = render(ui(1));
    await act(async () => {});
    getAligned().mockReturnValueOnce(new Promise(() => {}));
    rerender(ui(2));
    expect(bText()).toBe(`101|${AlignmentQuality.Exact}`);
  });

  it("ignores a stale answer that arrives after the frame changed", async () => {
    const first = deferred<Aligned>();
    getAligned().mockReturnValueOnce(first.promise);
    const { rerender } = render(ui(1));
    rerender(ui(2));
    await act(async () => {});
    await act(async () => first.resolve(ok(999)));
    expect(bText()).toBe(`102|${AlignmentQuality.Exact}`);
  });

  it("does not update after unmount", async () => {
    const d = deferred<Aligned>();
    getAligned().mockReturnValueOnce(d.promise);
    const errSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    const { unmount } = render(ui(1));
    unmount();
    await act(async () => d.resolve(ok(5)));
    expect(errSpy).not.toHaveBeenCalled();
    errSpy.mockRestore();
  });
});
