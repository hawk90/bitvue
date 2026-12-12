/**
 * CompareWorkspace branches with the real CompareProvider and CompareControls over a mocked
 * bridge: workspace creation failing, only one stream having frames, two streams of different
 * resolutions, sync on/off when stream A's frame changes, offset +/-/reset (and a refused
 * offset), find-first-diff found / not found, and the split view. The players, diff overlay and
 * split view are stubs that show the props they get.
 */
import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent, act } from "@/test/test-utils";
import { muteBridgeUnavailableLogs } from "@/test/muteBridgeUnavailable";
import {
  AlignmentConfidence,
  AlignmentMethod,
  AlignmentQuality,
  SyncMode,
  type FrameInfo,
} from "@/types/video";
import type { CompareWorkspaceSummary } from "@/services/electronBridgeService";

const bridge = vi.hoisted(() => ({
  createCompareWorkspace: vi.fn(),
  getFramesChunk: vi.fn(),
  getAlignedFrame: vi.fn(),
  setSyncMode: vi.fn(),
  setManualOffset: vi.fn(),
  resetOffset: vi.fn(),
  findFirstDiffFrameAb: vi.fn(),
}));

vi.mock("@/services/electronBridgeService", async (importOriginal) => ({
  ...(await importOriginal<object>()),
  ...bridge,
}));
vi.mock("@/hooks/useExportEvidenceBundle", () => ({
  useExportEvidenceBundle: () => vi.fn(),
}));
vi.mock("@/components/CompareWorkspace/StreamPlayer", () => ({
  default: (p: {
    streamLabel: string;
    frames: FrameInfo[];
    currentFrame: number;
    onFrameChange: (i: number) => void;
    alignedFrame?: number | null;
  }) => (
    <div data-testid={`player-${p.streamLabel}`}>
      {`frames=${p.frames.length} current=${p.currentFrame} aligned=${p.alignedFrame}`}
      <button onClick={() => p.onFrameChange(5)}>
        {`goto5-${p.streamLabel}`}
      </button>
    </div>
  ),
}));
vi.mock("@/components/CompareWorkspace/DiffOverlay", () => ({
  default: (p: { mode: string; frameA: FrameInfo; frameB: FrameInfo }) => (
    <div
      data-testid="diff-overlay"
      data-pair={`${p.frameA.frame_index},${p.frameB.frame_index}`}
    >
      {p.mode}
    </div>
  ),
}));
vi.mock("@/components/CompareWorkspace/SplitView", () => ({
  default: (p: { orientation: string }) => (
    <div data-testid="split-view">{p.orientation}</div>
  ),
}));

import { CompareProvider, useCompare } from "@/contexts/CompareContext";
import CompareWorkspace from "@/components/CompareWorkspace/CompareWorkspace";

muteBridgeUnavailableLogs();

const frame = (i: number): FrameInfo =>
  ({ frame_index: i, frame_type: "P", size: 100 }) as FrameInfo;
const FRAMES_A = [frame(0), frame(1), frame(2)];

function summary(
  over: Partial<CompareWorkspaceSummary> = {},
): CompareWorkspaceSummary {
  return {
    total_frames: 3,
    diff_enabled: true,
    disable_reason: null,
    sync_mode: SyncMode.Off,
    manual_offset: 0,
    resolution_info: {
      stream_a: [1920, 1080],
      stream_b: [1920, 1080],
      tolerance: 0.05,
      is_compatible: true,
      mismatch_percentage: 0,
      is_exact_match: true,
      scale_indicator: "1:1",
    },
    alignment: {
      method: AlignmentMethod.PtsExact,
      confidence: AlignmentConfidence.High,
      gap_count: 0,
      gap_percentage: 0,
      total_pairs: 3,
    },
    ...over,
  };
}

function unitsB(n: number) {
  return Array.from({ length: n }, (_, i) => ({
    key: null,
    unit_type: "Frame",
    offset: i * 100,
    size: 100,
    frame_index: i,
    frame_type: "P",
    pts: i,
    dts: null,
    display_name: "Frame",
    children: [],
    qp_avg: null,
    mv_grid: null,
    temporal_id: null,
    ref_frames: null,
    ref_slots: null,
  }));
}

/** Mounts the workspace the way App.tsx does: provider state feeds the props. */
function Harness({
  framesA,
  onFrameChangeA,
}: {
  framesA: FrameInfo[];
  onFrameChangeA: (i: number) => void;
}) {
  const c = useCompare();
  harness.create = c.createWorkspace;
  harness.error = c.error;
  return (
    <CompareWorkspace
      framesA={framesA}
      framesB={c.framesB}
      currentFrameA={c.currentFrameA}
      currentFrameB={c.currentFrameB}
      onFrameChangeA={(i) => {
        onFrameChangeA(i);
        c.setFrameA(i);
      }}
      onFrameChangeB={c.setFrameB}
    />
  );
}
const harness: {
  create?: () => Promise<string | null>;
  error?: string | null;
} = {};

async function mount(
  ws: CompareWorkspaceSummary | Error,
  framesB = 3,
  framesA = FRAMES_A,
) {
  if (ws instanceof Error) bridge.createCompareWorkspace.mockRejectedValue(ws);
  else bridge.createCompareWorkspace.mockResolvedValue(ws);
  bridge.getFramesChunk.mockResolvedValue({
    indexed: true,
    units: unitsB(framesB),
    total_count: framesB,
  });
  const onFrameChangeA = vi.fn();
  const utils = render(
    <CompareProvider>
      <Harness framesA={framesA} onFrameChangeA={onFrameChangeA} />
    </CompareProvider>,
  );
  let created: string | null = null;
  await act(async () => {
    created = await harness.create!();
  });
  return { ...utils, onFrameChangeA, created };
}

beforeEach(() => {
  Object.values(bridge).forEach((m) => m.mockReset());
  bridge.getAlignedFrame.mockResolvedValue({
    stream_b_frame_idx: 2,
    quality: AlignmentQuality.Exact,
  });
  bridge.setSyncMode.mockResolvedValue({});
  bridge.setManualOffset.mockResolvedValue({});
  harness.error = null;
});

describe("CompareWorkspace — loading", () => {
  it("no workspace and no error renders nothing", () => {
    const { container } = render(
      <CompareProvider>
        <Harness framesA={FRAMES_A} onFrameChangeA={vi.fn()} />
      </CompareProvider>,
    );
    expect(container.querySelector(".compare-workspace")).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("creating the workspace fails: returns the message for the caller, renders nothing (#899)", async () => {
    const errSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    const { container, created } = await mount(
      new Error(
        "bitvue-sidecar request failed [NO_STREAM]: stream B is not open",
      ),
    );
    expect(created).toBe(
      "bitvue-sidecar request failed [NO_STREAM]: stream B is not open",
    );
    // not put in `error` too: useAppFileOperations shows it once, above the main view
    expect(harness.error).toBeNull();
    expect(container.querySelector(".compare-workspace")).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
    errSpy.mockRestore();
  });

  it("loading stream B's frames fails: returned the same way (#899)", async () => {
    const errSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    bridge.createCompareWorkspace.mockResolvedValue(summary());
    bridge.getFramesChunk.mockRejectedValue(new Error("index not ready"));
    const { container } = render(
      <CompareProvider>
        <Harness framesA={FRAMES_A} onFrameChangeA={vi.fn()} />
      </CompareProvider>,
    );
    let created: string | null = null;
    await act(async () => {
      created = await harness.create!();
    });
    expect(created).toBe("index not ready");
    expect(harness.error).toBeNull();
    expect(container.querySelector(".compare-workspace")).toBeNull();
    errSpy.mockRestore();
  });

  it("a workspace that is created resolves null", async () => {
    const { created } = await mount(summary());
    expect(created).toBeNull();
  });
});

describe("CompareWorkspace — only one stream has frames", () => {
  it("stream B with no frames: header says 0 frames, B's player gets an empty list", async () => {
    await mount(summary(), 0);
    expect(screen.getByText(/1920x1080 • 0 frames/)).toBeInTheDocument();
    expect(screen.getByTestId("player-B").textContent).toContain("frames=0");
    expect(screen.getByTestId("player-A").textContent).toContain("frames=3");
  });

  it("Show Diff with no B frame draws no diff overlay", async () => {
    await mount(summary(), 0);
    fireEvent.click(screen.getByRole("checkbox"));
    expect(screen.queryByTestId("diff-overlay")).toBeNull();
    // the mode selector still appears, the overlay just has nothing to compare
    expect(screen.getByRole("combobox")).toBeInTheDocument();
  });

  it("stream A with no frames: no diff overlay either", async () => {
    await mount(summary(), 3, []);
    fireEvent.click(screen.getByRole("checkbox"));
    expect(screen.queryByTestId("diff-overlay")).toBeNull();
    expect(screen.getAllByText(/• 0 frames/)).toHaveLength(1);
  });

  it("both have frames: Show Diff draws the overlay in the chosen mode", async () => {
    await mount(summary(), 3);
    fireEvent.click(screen.getByRole("checkbox"));
    expect(screen.getByTestId("diff-overlay").textContent).toBe("abs");
    fireEvent.change(screen.getByRole("combobox"), {
      target: { value: "signed" },
    });
    expect(screen.getByTestId("diff-overlay").textContent).toBe("signed");
  });
});

describe("CompareWorkspace — the diff compares the displayed pair (#714)", () => {
  const pairShown = () =>
    screen.getByTestId("diff-overlay").getAttribute("data-pair");

  it("Sync Off, B moved on its own: the overlay gets (A 0, B 5), not the aligned B", async () => {
    await mount(summary(), 6);
    fireEvent.click(screen.getByRole("checkbox"));
    expect(pairShown()).toBe("0,0");
    await act(async () => {
      fireEvent.click(screen.getByText("goto5-B"));
    });
    expect(screen.getByTestId("player-B").textContent).toContain("current=5");
    expect(pairShown()).toBe("0,5");
  });

  it("B moved past its last frame (end of stream): no overlay", async () => {
    await mount(summary(), 3);
    fireEvent.click(screen.getByRole("checkbox"));
    expect(pairShown()).toBe("0,0");
    await act(async () => {
      fireEvent.click(screen.getByText("goto5-B"));
    });
    expect(screen.queryByTestId("diff-overlay")).toBeNull();
  });
});

describe("CompareWorkspace — streams of different resolutions", () => {
  const mismatched = summary({
    diff_enabled: false,
    disable_reason: "Resolution mismatch: 1920x1080 vs 1280x720",
    resolution_info: {
      stream_a: [1920, 1080],
      stream_b: [1280, 720],
      tolerance: 0.05,
      is_compatible: false,
      mismatch_percentage: 33.3,
      is_exact_match: false,
      scale_indicator: "1.5:1",
    },
  });

  it("warns with the reason and shows each stream's own size", async () => {
    await mount(mismatched);
    expect(
      screen.getByText("Resolution mismatch: 1920x1080 vs 1280x720"),
    ).toBeInTheDocument();
    expect(screen.getByText(/1920x1080 • 3 frames/)).toBeInTheDocument();
    expect(screen.getByText(/1280x720 • 3 frames/)).toBeInTheDocument();
  });

  it("offers no diff toggle and no first-diff scan", async () => {
    await mount(mismatched);
    expect(screen.queryByRole("checkbox")).toBeNull();
    expect(screen.queryByText("Find First Diff")).toBeNull();
  });

  it("compatible streams show no warning", async () => {
    const { container } = await mount(summary());
    expect(container.querySelector(".compare-warning")).toBeNull();
  });
});

describe("CompareWorkspace — sync when stream A's frame changes", () => {
  it("sync Off: B does not follow", async () => {
    const { onFrameChangeA } = await mount(summary());
    await act(async () => {
      fireEvent.click(screen.getByText("goto5-A"));
    });
    expect(onFrameChangeA).toHaveBeenCalledWith(5);
    expect(screen.getByTestId("player-B").textContent).toContain("current=0");
  });

  it("sync cycles Off -> Playhead -> Full -> Off through the bridge", async () => {
    await mount(summary());
    for (const next of [SyncMode.Playhead, SyncMode.Full, SyncMode.Off]) {
      await act(async () => {
        fireEvent.click(screen.getByRole("button", { name: /Sync:/ }));
      });
      expect(bridge.setSyncMode).toHaveBeenLastCalledWith(next);
      expect(screen.getByText(`Sync: ${next}`)).toBeInTheDocument();
    }
  });

  it("sync on: B jumps to the aligned frame", async () => {
    await mount(summary({ sync_mode: SyncMode.Playhead }));
    await act(async () => {
      fireEvent.click(screen.getByText("goto5-A"));
    });
    expect(bridge.getAlignedFrame).toHaveBeenCalledWith(5);
    expect(screen.getByTestId("player-B").textContent).toContain("current=2");
  });

  it("sync on, no aligned B frame (gap): B stays", async () => {
    bridge.getAlignedFrame.mockResolvedValue({
      stream_b_frame_idx: null,
      quality: null,
    });
    await mount(summary({ sync_mode: SyncMode.Full }));
    await act(async () => {
      fireEvent.click(screen.getByText("goto5-A"));
    });
    expect(screen.getByTestId("player-B").textContent).toContain("current=0");
  });

  it("sync on, the aligned-frame lookup fails: B stays, the error is kept", async () => {
    const errSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    await mount(summary({ sync_mode: SyncMode.Full }));
    bridge.getAlignedFrame.mockRejectedValue(new Error("no alignment"));
    await act(async () => {
      fireEvent.click(screen.getByText("goto5-A"));
    });
    expect(screen.getByTestId("player-B").textContent).toContain("current=0");
    expect(harness.error).toBe("no alignment");
    expect(screen.getByRole("alert")).toHaveTextContent(
      "Compare error: no alignment",
    );
    errSpy.mockRestore();
  });

  it("a refused sync mode is shown, and the next sync change that works clears it (#899)", async () => {
    const errSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    await mount(summary());
    expect(screen.queryByRole("alert")).toBeNull();
    bridge.setSyncMode.mockRejectedValueOnce(new Error("no stream B"));
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: /Sync:/ }));
    });
    expect(screen.getByRole("alert")).toHaveTextContent(
      "Compare error: no stream B",
    );
    expect(screen.getByText("Sync: Off")).toBeInTheDocument();
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: /Sync:/ }));
    });
    expect(screen.queryByRole("alert")).toBeNull();
    expect(harness.error).toBeNull();
    errSpy.mockRestore();
  });
});

describe("CompareWorkspace — manual offset", () => {
  it("+ and − step the offset; Reset goes back to 0", async () => {
    const { container } = await mount(summary());
    const footerOffset = () =>
      container.querySelector(".alignment-summary")!.children[1].textContent;
    await act(async () => {
      fireEvent.click(screen.getByTitle("Increase offset (B leads A)"));
    });
    expect(bridge.setManualOffset).toHaveBeenLastCalledWith(1);
    expect(footerOffset()).toBe("Offset: +1");
    expect(container.querySelector(".offset-value")!.textContent).toBe("+1");
    await act(async () => {
      fireEvent.click(screen.getByTitle("Decrease offset (B lags A)"));
    });
    await act(async () => {
      fireEvent.click(screen.getByTitle("Decrease offset (B lags A)"));
    });
    expect(footerOffset()).toBe("Offset: -1");
    expect(container.querySelector(".offset-value")!.textContent).toBe("-1");
    await act(async () => {
      fireEvent.click(screen.getByTitle("Reset offset to 0"));
    });
    expect(bridge.setManualOffset).toHaveBeenLastCalledWith(0);
    expect(footerOffset()).toBe("Offset: 0");
  });

  it("a refused offset leaves the shown offset as it was", async () => {
    const errSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    bridge.setManualOffset.mockRejectedValue(new Error("offset out of range"));
    const { container } = await mount(summary({ manual_offset: 3 }));
    await act(async () => {
      fireEvent.click(screen.getByTitle("Increase offset (B leads A)"));
    });
    expect(bridge.setManualOffset).toHaveBeenCalledWith(4);
    expect(container.querySelector(".offset-value")!.textContent).toBe("+3");
    expect(harness.error).toBe("offset out of range");
    expect(screen.getByRole("alert")).toHaveTextContent(
      "Compare error: offset out of range",
    );
    // a Reset that works clears it (#899)
    bridge.setManualOffset.mockResolvedValue({});
    await act(async () => {
      fireEvent.click(screen.getByTitle("Reset offset to 0"));
    });
    expect(screen.queryByRole("alert")).toBeNull();
    errSpy.mockRestore();
  });
});

describe("CompareWorkspace — find first diff", () => {
  it("found: jumps stream A to that frame", async () => {
    bridge.findFirstDiffFrameAb.mockResolvedValue({
      frame_index: 1,
      total_checked: 2,
    });
    const { onFrameChangeA } = await mount(summary());
    await act(async () => {
      fireEvent.click(screen.getByText("Find First Diff"));
    });
    expect(onFrameChangeA).toHaveBeenCalledWith(1);
    expect(screen.queryByText(/No differences found/)).toBeNull();
  });

  it("none found: says how many frames were checked", async () => {
    bridge.findFirstDiffFrameAb.mockResolvedValue({
      frame_index: null,
      total_checked: 3,
    });
    const { onFrameChangeA } = await mount(summary());
    await act(async () => {
      fireEvent.click(screen.getByText("Find First Diff"));
    });
    expect(
      screen.getByText("No differences found (3 frames checked)"),
    ).toBeInTheDocument();
    expect(onFrameChangeA).not.toHaveBeenCalled();
  });

  it("a failed scan says it failed instead of 'No differences found' (#895)", async () => {
    const errSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    bridge.findFirstDiffFrameAb.mockRejectedValueOnce(
      new Error("decode failed at frame 2"),
    );
    const { onFrameChangeA } = await mount(summary());
    await act(async () => {
      fireEvent.click(screen.getByText("Find First Diff"));
    });
    expect(screen.queryByText(/No differences found/)).toBeNull();
    // one banner, not the same failure twice (#899)
    expect(screen.getByRole("alert")).toHaveTextContent(
      "Find First Diff failed: decode failed at frame 2",
    );
    expect(onFrameChangeA).not.toHaveBeenCalled();

    // a later scan that works replaces the failure
    bridge.findFirstDiffFrameAb.mockResolvedValueOnce({
      frame_index: null,
      total_checked: 3,
    });
    await act(async () => {
      fireEvent.click(screen.getByText("Find First Diff"));
    });
    expect(screen.queryByRole("alert")).toBeNull();
    expect(
      screen.getByText("No differences found (3 frames checked)"),
    ).toBeInTheDocument();
    errSpy.mockRestore();
  });

  it("the button is disabled and reads Scanning… while the scan runs", async () => {
    let finish!: (v: unknown) => void;
    bridge.findFirstDiffFrameAb.mockReturnValue(
      new Promise((r) => {
        finish = r;
      }),
    );
    await mount(summary());
    await act(async () => {
      fireEvent.click(screen.getByText("Find First Diff"));
    });
    expect(screen.getByText("Scanning…")).toBeDisabled();
    await act(async () => finish({ frame_index: null, total_checked: 0 }));
    expect(screen.getByText("Find First Diff")).not.toBeDisabled();
  });
});

describe("CompareWorkspace — view mode and footer", () => {
  it("Split replaces the two players and hides the diff controls", async () => {
    await mount(summary());
    fireEvent.click(screen.getByRole("button", { name: "Split" }));
    expect(screen.getByTestId("split-view").textContent).toBe("vertical");
    expect(screen.queryByTestId("player-A")).toBeNull();
    expect(screen.queryByRole("checkbox")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "H" }));
    expect(screen.getByTestId("split-view").textContent).toBe("horizontal");
    expect(screen.getByRole("button", { name: "H" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    fireEvent.click(screen.getByRole("button", { name: "Side-by-Side" }));
    expect(screen.queryByTestId("split-view")).toBeNull();
    expect(screen.getByTestId("player-A")).toBeInTheDocument();
  });

  it("shows gaps and confidence; gap percentage only when above 0", async () => {
    const { container } = await mount(
      summary({
        alignment: {
          method: AlignmentMethod.PtsNearest,
          confidence: AlignmentConfidence.Low,
          gap_count: 4,
          gap_percentage: 12.345,
          total_pairs: 30,
        },
      }),
    );
    expect(screen.getByText("Gap: 4 frames")).toBeInTheDocument();
    expect(screen.getByText("12.3% gaps")).toBeInTheDocument();
    expect(container.querySelector(".quality-low")).not.toBeNull();
    expect(container.querySelector(".confidence-low")).not.toBeNull();
  });

  it("no gap percentage text at 0%", async () => {
    await mount(summary());
    expect(screen.queryByText(/% gaps/)).toBeNull();
  });

  it("stream B's player gets the looked-up aligned frame", async () => {
    await mount(summary());
    expect(screen.getByTestId("player-B").textContent).toContain("aligned=2");
  });
});
