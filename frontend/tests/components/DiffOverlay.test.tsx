/**
 * DiffOverlay: behaviour contract of the get_diff_frame call (heatmap tier on success, fallback
 * on failure, re-fetch on frame/mode change, stale response dropped, previous heatmap kept while
 * the next one loads). Must hold for the hand-written `cancelled` effect and for the
 * useBridgeQuery replacement (#631).
 */
import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, act } from "@testing-library/react";
import DiffOverlay from "@/components/CompareWorkspace/DiffOverlay";
import type { FrameInfo } from "@/types/video";

const { getDiffFrame } = vi.hoisted(() => ({ getDiffFrame: vi.fn() }));
vi.mock("@/services/electronBridgeService", () => ({ getDiffFrame }));

function frame(i: number): FrameInfo {
  return { frame_index: i, frame_type: "P", size: 100 } as FrameInfo;
}

function heat(max: number) {
  return {
    frame_width: 4,
    frame_height: 4,
    heatmap_width: 2,
    heatmap_height: 2,
    values: [0, 1, 2, 3],
    mode: "abs",
    min_value: 0,
    max_value: max,
  };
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

describe("DiffOverlay get_diff_frame call", () => {
  beforeEach(() => {
    getDiffFrame.mockReset();
  });

  it("uses the size fallback until the heatmap arrives, then the real heatmap", async () => {
    const d = deferred<ReturnType<typeof heat>>();
    getDiffFrame.mockReturnValue(d.promise);
    render(<DiffOverlay frameA={frame(2)} frameB={frame(2)} mode="abs" />);
    expect(screen.getByText(/size approx/)).toBeInTheDocument();
    expect(getDiffFrame).toHaveBeenCalledWith(2, "abs", 2);
    await act(async () => d.resolve(heat(7)));
    expect(screen.getByText(/real diff heatmap/)).toBeInTheDocument();
    expect(screen.getByText(/max:/).textContent).toContain("7.0");
  });

  it("falls back when the call fails", async () => {
    getDiffFrame.mockImplementation(() =>
      Promise.reject(new Error("no workspace")),
    );
    render(<DiffOverlay frameA={frame(0)} frameB={frame(0)} mode="abs" />);
    await new Promise((r) => setTimeout(r, 10));
    expect(screen.getByText(/size approx/)).toBeInTheDocument();
  });

  it("drops to the fallback when a later call fails after an earlier success", async () => {
    getDiffFrame.mockResolvedValueOnce(heat(5));
    const { rerender } = render(
      <DiffOverlay frameA={frame(0)} frameB={frame(0)} mode="abs" />,
    );
    await screen.findByText(/real diff heatmap/);
    getDiffFrame.mockRejectedValueOnce(new Error("x"));
    rerender(<DiffOverlay frameA={frame(1)} frameB={frame(1)} mode="abs" />);
    await act(async () => {});
    expect(screen.getByText(/size approx/)).toBeInTheDocument();
  });

  it("keeps the previous heatmap while the next one loads", async () => {
    getDiffFrame.mockResolvedValueOnce(heat(5));
    const { rerender } = render(
      <DiffOverlay frameA={frame(0)} frameB={frame(0)} mode="abs" />,
    );
    await screen.findByText(/real diff heatmap/);
    getDiffFrame.mockReturnValueOnce(new Promise(() => {}));
    rerender(<DiffOverlay frameA={frame(1)} frameB={frame(1)} mode="abs" />);
    expect(screen.getByText(/real diff heatmap/)).toBeInTheDocument();
  });

  it("re-fetches on A/B frame index and mode change, not on unrelated re-render", async () => {
    getDiffFrame.mockResolvedValue(heat(1));
    const { rerender } = render(
      <DiffOverlay frameA={frame(0)} frameB={frame(0)} mode="abs" />,
    );
    await act(async () => {});
    rerender(<DiffOverlay frameA={frame(0)} frameB={frame(0)} mode="abs" />);
    expect(getDiffFrame).toHaveBeenCalledTimes(1);
    // New frame objects, same indices: no re-fetch.
    rerender(<DiffOverlay frameA={frame(0)} frameB={frame(0)} mode="abs" />);
    expect(getDiffFrame).toHaveBeenCalledTimes(1);
    // Only B moved (Sync Off): the displayed pair changed, so re-fetch (#714).
    rerender(<DiffOverlay frameA={frame(0)} frameB={frame(5)} mode="abs" />);
    expect(getDiffFrame).toHaveBeenLastCalledWith(0, "abs", 5);
    rerender(<DiffOverlay frameA={frame(1)} frameB={frame(1)} mode="abs" />);
    expect(getDiffFrame).toHaveBeenLastCalledWith(1, "abs", 1);
    rerender(<DiffOverlay frameA={frame(1)} frameB={frame(1)} mode="signed" />);
    expect(getDiffFrame).toHaveBeenLastCalledWith(1, "signed", 1);
    expect(getDiffFrame).toHaveBeenCalledTimes(4);
  });

  it("ignores a stale response that resolves after the frame changed", async () => {
    const first = deferred<ReturnType<typeof heat>>();
    const second = deferred<ReturnType<typeof heat>>();
    getDiffFrame
      .mockReturnValueOnce(first.promise)
      .mockReturnValueOnce(second.promise);
    const { rerender } = render(
      <DiffOverlay frameA={frame(0)} frameB={frame(0)} mode="abs" />,
    );
    rerender(<DiffOverlay frameA={frame(1)} frameB={frame(1)} mode="abs" />);
    await act(async () => second.resolve(heat(22)));
    await act(async () => first.resolve(heat(11)));
    expect(screen.getByText(/max:/).textContent).toContain("22.0");
  });

  it("does not update after unmount", async () => {
    const d = deferred<ReturnType<typeof heat>>();
    getDiffFrame.mockReturnValue(d.promise);
    const errSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    const { unmount } = render(
      <DiffOverlay frameA={frame(0)} frameB={frame(0)} mode="abs" />,
    );
    unmount();
    await act(async () => d.resolve(heat(1)));
    expect(errSpy).not.toHaveBeenCalled();
    errSpy.mockRestore();
  });
});
