/**
 * StatisticsTab output pinned before the #650 split: the full DOM for representative inputs
 * (snapshots), the computed numbers, and the QP histogram load button.
 */
import { describe, it, expect, vi, beforeEach } from "vitest";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { StatisticsTab } from "@/components/panels/SyntaxDetailPanel/StatisticsTab";

const { getCodecExtendedInfo } = vi.hoisted(() => ({
  getCodecExtendedInfo: vi.fn(),
}));
vi.mock("@/services/electronBridgeService", () => ({ getCodecExtendedInfo }));

const frames = [
  { frame_index: 0, frame_type: "I", size: 50000 },
  { frame_index: 1, frame_type: "P", size: 30000 },
  { frame_index: 2, frame_type: "B", size: 20000 },
  { frame_index: 3, frame_type: "key", size: 70000 },
  { frame_index: 4, frame_type: "P", size: 10000 },
  { frame_index: 5, frame_type: "BI", size: 15000 },
];
const current = {
  frame_index: 2,
  frame_type: "B",
  size: 20000,
  temporal_id: 1,
  display_order: 1,
  coding_order: 2,
  ref_frames: [0, 1],
};

/** "label:" -> value text of a stats grid. */
function grid(container: HTMLElement, header: string) {
  const section = Array.from(container.querySelectorAll(".stats-section")).find(
    (s) => s.querySelector(".stats-header")?.textContent?.startsWith(header),
  )!;
  const out: Record<string, string> = {};
  section.querySelectorAll(".stats-label").forEach((l) => {
    out[l.textContent!] = l.nextElementSibling!.textContent!;
  });
  return out;
}

function legend(container: HTMLElement, header: string) {
  const section = Array.from(container.querySelectorAll(".stats-section")).find(
    (s) => s.querySelector(".stats-header")?.textContent === header,
  )!;
  return Array.from(section.querySelectorAll(".stats-legend-item")).map((i) =>
    Array.from(i.querySelectorAll("span"))
      .map((s) => s.textContent)
      .filter(Boolean)
      .join(" "),
  );
}

beforeEach(() => {
  getCodecExtendedInfo.mockReset();
});

describe("StatisticsTab full render (#650)", () => {
  it("mixed stream, current frame, file open: DOM snapshot", () => {
    const { container } = render(
      <StatisticsTab
        currentFrame={current}
        frames={frames}
        filePath="/x.ivf"
        frameIndex={2}
      />,
    );
    expect(container.innerHTML).toMatchSnapshot();
  });

  it("no frames, no current frame, no file: DOM snapshot", () => {
    const { container } = render(
      <StatisticsTab currentFrame={null} frames={[]} />,
    );
    expect(container.innerHTML).toMatchSnapshot();
    expect(container.querySelectorAll(".stats-section")).toHaveLength(1);
  });

  it("one frame type only: DOM snapshot (full-circle pie)", () => {
    const one = [
      { frame_index: 0, frame_type: "P", size: 3 * 1024 * 1024 },
      { frame_index: 1, frame_type: "P", size: 1024 },
    ];
    const { container } = render(
      <StatisticsTab currentFrame={one[1]} frames={one} />,
    );
    expect(container.innerHTML).toMatchSnapshot();
  });
});

describe("StatisticsTab numbers (#650)", () => {
  it("frame-type legend: counts and percentages, most frequent first", () => {
    const { container } = render(
      <StatisticsTab currentFrame={current} frames={frames} />,
    );
    expect(legend(container, "Frame Type Distribution")).toEqual([
      "P 2 33.3%",
      "I 1 16.7%",
      "B 1 16.7%",
      "KEY 1 16.7%",
      "BI 1 16.7%",
    ]);
  });

  it("intra/inter legend groups I/KEY as Intra and B/BI as B-Inter", () => {
    const { container } = render(
      <StatisticsTab currentFrame={current} frames={frames} />,
    );
    expect(legend(container, "Intra / Inter Ratio")).toEqual([
      "Intra 2 33.3%",
      "P-Inter 2 33.3%",
      "B-Inter 2 33.3%",
    ]);
  });

  it("stream table: totals, average, max/min frame and per-type counts", () => {
    const { container } = render(
      <StatisticsTab currentFrame={current} frames={frames} />,
    );
    expect(grid(container, "Stream Statistics")).toEqual({
      "Total Frames:": "6",
      "Total Size:": "190.43 KB",
      "Avg Size:": "31.74 KB",
      "Max Frame:": "#3 (68.36 KB)",
      "Min Frame:": "#4 (9.77 KB)",
      "P Frames:": "2",
      "I Frames:": "1",
      "B Frames:": "1",
      "KEY Frames:": "1",
      "BI Frames:": "1",
    });
    expect(grid(container, "Current Frame")).toEqual({
      "Index:": "2",
      "Type:": "B",
      "Size:": "19.53 KB",
      "Temporal ID:": "1",
      "Display Order:": "1",
      "Coding Order:": "2",
      "References:": "2",
    });
  });

  it("total size switches to MB at 1 MiB", () => {
    const big = [{ frame_index: 0, frame_type: "I", size: 1024 * 1024 }];
    const { container } = render(
      <StatisticsTab currentFrame={null} frames={big} />,
    );
    expect(grid(container, "Stream Statistics")["Total Size:"]).toBe("1.00 MB");
  });

  it("size sparkline: one bar per frame, the current one highlighted", () => {
    const { container } = render(
      <StatisticsTab currentFrame={current} frames={frames} />,
    );
    const bars = container.querySelectorAll(".stats-chart-bar rect");
    expect(bars).toHaveLength(frames.length);
    expect((bars[2] as SVGElement).style.fill).toBe("var(--text-bright)");
    expect(bars[2].getAttribute("opacity")).toBe("1");
    expect(bars[0].getAttribute("opacity")).toBe("0.75");
    expect(bars[3].getAttribute("height")).toBe("52");
    expect(screen.getByText("#3 key — 68.36 KB")).toBeInTheDocument();
  });

  it("a frame with no references shows no References row", () => {
    const { container } = render(
      <StatisticsTab
        currentFrame={{ ...current, ref_frames: [] }}
        frames={frames}
      />,
    );
    expect(grid(container, "Current Frame")["References:"]).toBeUndefined();
  });
});

describe("StatisticsTab QP distribution (#650)", () => {
  it("hidden without a file", () => {
    render(<StatisticsTab currentFrame={current} frames={frames} />);
    expect(screen.queryByText("QP Distribution")).not.toBeInTheDocument();
  });

  it("Load fetches the histogram for frameIndex and draws it", async () => {
    let resolve!: (v: unknown) => void;
    getCodecExtendedInfo.mockReturnValue(
      new Promise((r) => {
        resolve = r;
      }),
    );
    const { container } = render(
      <StatisticsTab
        currentFrame={current}
        frames={frames}
        filePath="/x.ivf"
        frameIndex={4}
      />,
    );
    expect(
      screen.getByText("Press Load to compute QP distribution"),
    ).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Load" }));
    expect(getCodecExtendedInfo).toHaveBeenCalledWith(4);
    expect(screen.getByRole("button", { name: "…" })).toBeDisabled();
    expect(
      screen.queryByText("Press Load to compute QP distribution"),
    ).not.toBeInTheDocument();
    await act(async () => {
      resolve({
        qp_histogram: [
          { qp: 20, count: 3 },
          { qp: 30, count: 6 },
          { qp: 60, count: 1 },
        ],
      });
    });
    expect(screen.getByRole("button", { name: "⟳" })).toBeEnabled();
    expect(screen.getByText("QP 20")).toBeInTheDocument();
    expect(screen.getByText("QP 60")).toBeInTheDocument();
    const qpBars = Array.from(
      container.querySelectorAll(".stats-chart-bar"),
    )[1].querySelectorAll("rect");
    expect(qpBars).toHaveLength(3);
    expect(Array.from(qpBars).map((b) => b.getAttribute("fill"))).toEqual([
      "rgb(73, 93, 147)",
      "rgb(110, 140, 110)",
      "rgb(220, 0, 0)",
    ]);
    expect(Array.from(qpBars).map((b) => b.getAttribute("height"))).toEqual([
      "26",
      "52",
      "8.666666666666666",
    ]);
    expect(container.innerHTML).toMatchSnapshot();
  });

  it("frameIndex defaults to 0; a missing histogram stays empty", async () => {
    getCodecExtendedInfo.mockResolvedValue({});
    render(
      <StatisticsTab currentFrame={null} frames={frames} filePath="/x.ivf" />,
    );
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Load" }));
    });
    expect(getCodecExtendedInfo).toHaveBeenCalledWith(0);
    expect(screen.getByRole("button", { name: "Load" })).toBeEnabled();
    expect(
      screen.getByText("Press Load to compute QP distribution"),
    ).toBeInTheDocument();
  });

  it("Load uses the frame index of the latest render", async () => {
    getCodecExtendedInfo.mockResolvedValue({});
    const r = render(
      <StatisticsTab
        currentFrame={null}
        frames={frames}
        filePath="/x.ivf"
        frameIndex={1}
      />,
    );
    r.rerender(
      <StatisticsTab
        currentFrame={null}
        frames={frames}
        filePath="/x.ivf"
        frameIndex={5}
      />,
    );
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Load" }));
    });
    expect(getCodecExtendedInfo).toHaveBeenCalledWith(5);
  });

  it("a failed load warns and re-enables the button", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    getCodecExtendedInfo.mockRejectedValue(new Error("boom"));
    render(
      <StatisticsTab currentFrame={null} frames={frames} filePath="/x.ivf" />,
    );
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Load" }));
    });
    expect(warn).toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Load" })).toBeEnabled();
    warn.mockRestore();
  });
});
