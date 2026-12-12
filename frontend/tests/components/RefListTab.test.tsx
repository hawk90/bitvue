/**
 * RefListTab: behaviour contract of the sidecar call (stale response dropped, re-fetch on
 * filePath/frameIndex change, error shown). Written to hold both for the hand-written
 * `cancelled` effect and for its useBridgeQuery replacement (#631).
 */
import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, waitFor, act } from "@testing-library/react";
import RefListTab from "@/components/panels/SyntaxDetailPanel/RefListTab";

const { getCodecExtendedInfo } = vi.hoisted(() => ({
  getCodecExtendedInfo: vi.fn(),
}));
vi.mock("@/services/electronBridgeService", () => ({ getCodecExtendedInfo }));

function entry(slot: number, frameIndex: number) {
  return {
    list_idx: 0,
    slot,
    poc: frameIndex,
    frame_index: frameIndex,
    frame_type: "P",
    long_term: false,
    weight: null,
    offset: null,
  };
}

function info(frameIndex: number) {
  return { l0_refs: [entry(0, frameIndex)], l1_refs: [] };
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

describe("RefListTab sidecar call", () => {
  beforeEach(() => {
    getCodecExtendedInfo.mockReset();
  });

  it("does not call the sidecar without a file", () => {
    render(<RefListTab frameIndex={3} />);
    expect(getCodecExtendedInfo).not.toHaveBeenCalled();
    expect(screen.getByText("No file loaded")).toBeInTheDocument();
  });

  it("shows loading, then the references", async () => {
    const d = deferred<ReturnType<typeof info>>();
    getCodecExtendedInfo.mockReturnValue(d.promise);
    render(<RefListTab filePath="a.ivf" frameIndex={3} frameType="P" />);
    expect(screen.getByText(/Loading reference lists/)).toBeInTheDocument();
    await act(async () => d.resolve(info(1)));
    expect(await screen.findByText("1 reference")).toBeInTheDocument();
    expect(getCodecExtendedInfo).toHaveBeenCalledWith(3);
  });

  it("shows the error message when the call fails", async () => {
    getCodecExtendedInfo.mockRejectedValue(new Error("boom"));
    render(<RefListTab filePath="a.ivf" frameIndex={0} />);
    expect(await screen.findByText("Error: boom")).toBeInTheDocument();
  });

  it("re-fetches when frameIndex changes and ignores the stale response", async () => {
    const first = deferred<ReturnType<typeof info>>();
    const second = deferred<ReturnType<typeof info>>();
    getCodecExtendedInfo
      .mockReturnValueOnce(first.promise)
      .mockReturnValueOnce(second.promise);
    const { rerender } = render(
      <RefListTab filePath="a.ivf" frameIndex={1} frameType="P" />,
    );
    rerender(<RefListTab filePath="a.ivf" frameIndex={2} frameType="P" />);
    expect(getCodecExtendedInfo).toHaveBeenCalledTimes(2);
    expect(getCodecExtendedInfo).toHaveBeenLastCalledWith(2);

    await act(async () => second.resolve(info(22)));
    await waitFor(() => expect(screen.getByText("#22")).toBeInTheDocument());
    await act(async () => first.resolve(info(11)));
    expect(screen.queryByText("#11")).not.toBeInTheDocument();
    expect(screen.getByText("#22")).toBeInTheDocument();
  });

  it("ignores a response that arrives after unmount", async () => {
    const d = deferred<ReturnType<typeof info>>();
    getCodecExtendedInfo.mockReturnValue(d.promise);
    const errSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    const { unmount } = render(<RefListTab filePath="a.ivf" frameIndex={1} />);
    unmount();
    await act(async () => d.resolve(info(1)));
    expect(errSpy).not.toHaveBeenCalled();
    errSpy.mockRestore();
  });

  it("re-fetches when the file changes", async () => {
    getCodecExtendedInfo.mockResolvedValue(info(5));
    const { rerender } = render(
      <RefListTab filePath="a.ivf" frameIndex={1} frameType="P" />,
    );
    await screen.findByText("1 reference");
    rerender(<RefListTab filePath="b.ivf" frameIndex={1} frameType="P" />);
    await waitFor(() => expect(getCodecExtendedInfo).toHaveBeenCalledTimes(2));
  });
});

describe("RefListTab type colour (#707)", () => {
  beforeEach(() => {
    getCodecExtendedInfo.mockReset();
  });

  it.each([
    ["KEY", "var(--frame-i)"],
    ["P", "var(--frame-p)"],
    ["B", "var(--frame-b)"],
    ["BI", "var(--frame-unknown)"],
  ])(
    "a %s reference is drawn in %s, the filmstrip's colour",
    async (type, color) => {
      getCodecExtendedInfo.mockResolvedValue({
        l0_refs: [{ ...entry(0, 4), frame_type: type }],
        l1_refs: [],
      });
      render(<RefListTab filePath="a.ivf" frameIndex={5} frameType="P" />);
      const label = await screen.findByText(type);
      expect(label.style.color).toBe(color);
    },
  );
});
