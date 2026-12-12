/**
 * #714: the A/B difference map compares exactly the two frames the players show. It used to send
 * only A's index; the sidecar then diffed A against the PTS-aligned B frame, so with Sync Off
 * (A at 7, B at 0, same clip as both streams) the map read min 0 / max 0 and B wore an EXACT badge.
 */
import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, act } from "@testing-library/react";
import { displayedDiffPair, isOffAlignment } from "@/utils/comparePair";
import { AlignmentQuality, type FrameInfo } from "@/types/video";

const h = vi.hoisted(() => ({
  getDiffFrame: vi.fn(),
  getDecodedFrameYuv: vi.fn(),
  bridgeYuvToFrame: vi.fn(),
  compare: {} as Record<string, unknown>,
  overlayProps: [] as { a: number; b: number }[],
}));

vi.mock("@/services/electronBridgeService", () => ({
  getDiffFrame: h.getDiffFrame,
  getDecodedFrameYuv: h.getDecodedFrameYuv,
  bridgeYuvToFrame: h.bridgeYuvToFrame,
}));
vi.mock("@/components/panels/YuvViewerPanel/VideoCanvas", () => ({
  VideoCanvas: () => null,
}));
vi.mock("@/components/panels/YuvViewerPanel/FrameNavigationControls", () => ({
  FrameNavigationControls: () => null,
}));

import DiffOverlay from "@/components/CompareWorkspace/DiffOverlay";
import StreamPlayer from "@/components/CompareWorkspace/StreamPlayer";

const frame = (i: number): FrameInfo =>
  ({ frame_index: i, frame_type: "P", size: 100 }) as FrameInfo;
const clip = (n: number) => Array.from({ length: n }, (_, i) => frame(i));

function heat(max: number) {
  return {
    frame_width: 4,
    frame_height: 4,
    heatmap_width: 2,
    heatmap_height: 2,
    values: [0, max, 0, max],
    mode: "abs",
    min_value: 0,
    max_value: max,
  };
}

describe("displayedDiffPair", () => {
  const A = clip(12);
  const B = clip(12);
  const pair = (a: number, b: number, fa = A, fb = B) => {
    const p = displayedDiffPair(fa, fb, a, b);
    return p && [p.frameA.frame_index, p.frameB.frame_index];
  };

  it("Sync Off, A moved to 7 and B left at 0: the pair is (7, 0), not (7, 7)", () => {
    expect(pair(7, 0)).toEqual([7, 0]);
  });

  it("Sync on: B follows A, the pair is whatever the two cursors show", () => {
    for (let i = 0; i < 12; i++) expect(pair(i, i)).toEqual([i, i]);
  });

  it("a manual offset is already in B's cursor (A 5, offset +2 -> B 7)", () => {
    expect(pair(5, 7)).toEqual([5, 7]);
    expect(pair(5, 3)).toEqual([5, 3]);
  });

  it("end of stream: a cursor past either stream's end gives no pair", () => {
    const shortB = clip(4);
    expect(pair(7, 4, A, shortB)).toBeNull();
    expect(pair(12, 0)).toBeNull();
    expect(pair(11, 3, A, shortB)).toEqual([11, 3]);
    expect(pair(0, 0, [], B)).toBeNull();
    expect(pair(-1, 0)).toBeNull();
  });

  it("property: every in-range pair returns exactly the frames at the cursors", () => {
    const fa = clip(9);
    const fb = clip(5);
    for (let a = -1; a <= 10; a++)
      for (let b = -1; b <= 6; b++) {
        const p = displayedDiffPair(fa, fb, a, b);
        const inRange = a >= 0 && a < 9 && b >= 0 && b < 5;
        expect(p !== null).toBe(inRange);
        if (p) {
          expect(p.frameA).toBe(fa[a]);
          expect(p.frameB).toBe(fb[b]);
        }
      }
  });
});

describe("isOffAlignment", () => {
  it.each([
    [7, 0, true],
    [7, 7, false],
    [null, 3, false],
    [undefined, 3, false],
    [0, 0, false],
    [0, 1, true],
  ])("aligned %s, shown %s -> %s", (aligned, shown, expected) => {
    expect(isOffAlignment(aligned, shown)).toBe(expected);
  });
});

describe("DiffOverlay sends the displayed B frame", () => {
  beforeEach(() => {
    h.getDiffFrame.mockReset();
  });

  it("A 7 / B 0: asks for that pair and labels it", async () => {
    h.getDiffFrame.mockResolvedValue(heat(40));
    render(<DiffOverlay frameA={frame(7)} frameB={frame(0)} mode="abs" />);
    expect(h.getDiffFrame).toHaveBeenCalledWith(7, "abs", 0);
    expect(screen.getByTestId("diff-pair").textContent).toBe("A 7 vs B 0");
    await act(async () => {});
    expect(screen.getByText(/max:/).textContent).toContain("40.0");
  });

  it("moving only B re-fetches with the new B frame (A unchanged)", async () => {
    h.getDiffFrame.mockResolvedValue(heat(1));
    const { rerender } = render(
      <DiffOverlay frameA={frame(7)} frameB={frame(0)} mode="abs" />,
    );
    await act(async () => {});
    rerender(<DiffOverlay frameA={frame(7)} frameB={frame(1)} mode="abs" />);
    await act(async () => {});
    expect(h.getDiffFrame).toHaveBeenCalledTimes(2);
    expect(h.getDiffFrame).toHaveBeenLastCalledWith(7, "abs", 1);
    expect(screen.getByTestId("diff-pair").textContent).toBe("A 7 vs B 1");
  });
});

describe("stream B alignment badge", () => {
  beforeEach(() => {
    h.getDecodedFrameYuv.mockReset().mockReturnValue(new Promise(() => {}));
  });

  function player(currentFrame: number, alignedFrame: number | null) {
    return (
      <StreamPlayer
        frames={clip(12)}
        currentFrame={currentFrame}
        onFrameChange={() => {}}
        streamLabel="B"
        alignedFrame={alignedFrame}
        alignmentQuality={AlignmentQuality.Exact}
      />
    );
  }

  it("B on the aligned frame shows the alignment quality", () => {
    render(player(7, 7));
    expect(screen.getByTitle("Alignment: Exact")).toBeInTheDocument();
    expect(screen.queryByText(/Aligned B:/)).toBeNull();
  });

  it("B on another frame shows which frame is aligned, not EXACT", () => {
    render(player(0, 7));
    expect(screen.queryByTitle("Alignment: Exact")).toBeNull();
    expect(screen.getByText("Aligned B: 7")).toBeInTheDocument();
  });

  it("no aligned frame known yet keeps the quality badge", () => {
    render(player(0, null));
    expect(screen.getByTitle("Alignment: Exact")).toBeInTheDocument();
  });
});
