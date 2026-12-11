/**
 * YuvDiffPanel's crop and first-diff errors (#735): a crop the sidecar refuses is not shown as
 * applied, and a failed first-diff scan is shown instead of looking like "no difference". The crop
 * shown follows the loaded reference (#736).
 */
import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent, waitFor } from "@/test/test-utils";
import { act } from "@testing-library/react";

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
  ...bridge,
}));

import { YuvDiffProvider, useYuvDiff } from "@/contexts/YuvDiffContext";
import { YuvDiffPanel } from "@/components/panels/YuvDiffPanel";

let loadRef: () => Promise<void>;
function Loader() {
  const { loadFile } = useYuvDiff();
  loadRef = () =>
    loadFile({
      path: "/tmp/ref.yuv",
      width: 16,
      height: 16,
      format: "i420",
      bitdepth: 8,
    });
  return null;
}

async function renderLoaded(onJumpToFrame = vi.fn()) {
  render(
    <YuvDiffProvider>
      <Loader />
      <YuvDiffPanel currentFrameIndex={0} onJumpToFrame={onJumpToFrame} />
    </YuvDiffProvider>,
  );
  await act(async () => {
    await loadRef();
  });
  return onJumpToFrame;
}

function openCropDialogWithTop(top: number) {
  fireEvent.click(screen.getByRole("button", { name: "Crop…" }));
  fireEvent.change(screen.getByLabelText("Top"), {
    target: { value: String(top) },
  });
  fireEvent.click(screen.getByRole("button", { name: "Apply" }));
}

const REFUSED =
  "bitvue-sidecar request failed [INVALID_RANGE]: crop L0 R0 T16 B0 leaves nothing of a 16x16 frame";

describe("YuvDiffPanel crop and first-diff errors", () => {
  beforeEach(() => {
    Object.values(bridge).forEach((m) => m.mockReset());
    bridge.loadDebugYuv.mockResolvedValue({ success: true, frame_count: 5 });
    bridge.unloadDebugYuv.mockResolvedValue(undefined);
    bridge.setDebugYuvOffset.mockResolvedValue(undefined);
  });

  it("keeps the dialog open with the reason when the sidecar refuses the crop", async () => {
    bridge.setDebugYuvCrop.mockRejectedValueOnce(new Error(REFUSED));
    await renderLoaded();
    openCropDialogWithTop(16);

    expect(await screen.findByRole("alert")).toHaveTextContent(REFUSED);
    expect(screen.getByRole("dialog")).toBeInTheDocument();
    expect(bridge.setDebugYuvCrop).toHaveBeenCalledWith({
      left: 0,
      right: 0,
      top: 16,
      bottom: 0,
    });
    // The crop in effect did not change, so the panel does not claim one.
    expect(screen.queryByRole("button", { name: "Crop✓" })).toBeNull();

    // Cancelling drops the reason; reopening starts clean.
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Crop…" }));
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("shows the crop as applied only once the sidecar accepted it", async () => {
    let accept: () => void = () => {};
    bridge.setDebugYuvCrop.mockReturnValueOnce(
      new Promise<void>((resolve) => {
        accept = resolve;
      }),
    );
    await renderLoaded();
    openCropDialogWithTop(4);

    expect(screen.getByRole("dialog")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Crop✓" })).toBeNull();
    await act(async () => {
      accept();
    });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByRole("button", { name: "Crop✓" })).toHaveAttribute(
      "title",
      "Crop: L0 R0 T4 B0",
    );
  });

  it("shows a failed first-diff scan instead of looking like no difference", async () => {
    bridge.findFirstDiffFrame.mockRejectedValueOnce(
      new Error("read reference frame 1: failed to fill whole buffer"),
    );
    const onJump = await renderLoaded();
    fireEvent.click(screen.getByRole("button", { name: "Find First Diff" }));

    await waitFor(() =>
      expect(
        screen.getByText("read reference frame 1: failed to fill whole buffer"),
      ).toBeInTheDocument(),
    );
    expect(onJump).not.toHaveBeenCalled();

    // The next scan clears the old error.
    bridge.findFirstDiffFrame.mockResolvedValueOnce({ frame_index: 2 });
    fireEvent.click(screen.getByRole("button", { name: "Find First Diff" }));
    await waitFor(() => expect(onJump).toHaveBeenCalledWith(2));
    expect(
      screen.queryByText("read reference frame 1: failed to fill whole buffer"),
    ).toBeNull();
  });

  it("after another reference is loaded the panel shows that reference's crop, not the old one (#736)", async () => {
    bridge.setDebugYuvCrop.mockResolvedValueOnce(undefined);
    await renderLoaded();
    openCropDialogWithTop(4);
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "Crop✓" })).toBeInTheDocument(),
    );

    // The sidecar's new session starts with no crop, so the panel must too.
    await act(async () => {
      await loadRef();
    });
    expect(screen.queryByRole("button", { name: "Crop✓" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Crop…" }));
    expect(screen.getByLabelText("Top")).toHaveValue(0);
  });
});
