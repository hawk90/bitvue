/**
 * BitrateGraphPanel with `frames` passed in (how App mounts it, from FrameDataContext) and its x
 * axis. The fetch path is covered by BitrateGraphPanel.test.tsx.
 */

import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent } from "@/test/test-utils";
import { BitrateGraphPanel } from "../BitrateGraphPanel";
import {
  frameInfoToGraphFrame,
  type GraphFrame,
} from "@/services/electronBridgeService";
import type { FrameInfo } from "@/types/video";

const { getFramesChunk } = vi.hoisted(() => ({ getFramesChunk: vi.fn() }));

vi.mock("@/services/bridge/stream", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/services/bridge/stream")>()),
  getFramesChunk,
}));

const gf = (
  frame_index: number,
  frame_type: string,
  size: number,
  pts: number | null,
): GraphFrame => ({
  frame_index,
  frame_type,
  size,
  pts,
  ref_frames: null,
  temporal_id: null,
  qp: null,
});

describe("BitrateGraphPanel with provided frames", () => {
  beforeEach(() => {
    getFramesChunk.mockReset();
  });

  it("draws the given frames without asking the sidecar for them", () => {
    const { container } = render(
      <BitrateGraphPanel
        frames={[gf(0, "I", 9000, 0), gf(1, "P", 3000, 1), gf(2, "P", 2000, 2)]}
      />,
    );

    expect(container.querySelectorAll(".bitrate-bar")).toHaveLength(3);
    expect(
      screen.getByRole("button", { name: "Frame Size" }),
    ).toBeInTheDocument();
    // the dock tab is the title; the panel does not repeat it (#717)
    expect(screen.queryByText("Bitrate Graph")).toBeNull();
    expect(getFramesChunk).not.toHaveBeenCalled();
  });

  it("has no Reload button (the context owns the data)", () => {
    render(<BitrateGraphPanel frames={[gf(0, "I", 9000, 0)]} />);
    expect(screen.queryByText("Reload")).not.toBeInTheDocument();
  });

  it("shows the empty state for an empty list instead of fetching", () => {
    render(<BitrateGraphPanel frames={[]} />);
    expect(screen.getByText("No stream loaded")).toBeInTheDocument();
    expect(getFramesChunk).not.toHaveBeenCalled();
  });

  it("lays bars out in display order and says so", () => {
    // decode order I P B: the B frame (pts 1) is displayed before the P frame (pts 2)
    const { container } = render(
      <BitrateGraphPanel
        frames={[gf(0, "I", 100, 0), gf(1, "P", 100, 2), gf(2, "B", 100, 1)]}
      />,
    );

    const bars = Array.from(container.querySelectorAll(".bitrate-bar")).map(
      (el) => (el as HTMLElement).style.backgroundColor,
    );
    // bars carry their frame's theme colour -> I, B, P
    expect(bars).toEqual([
      "var(--frame-i)",
      "var(--frame-b)",
      "var(--frame-p)",
    ]);
    expect(screen.getByText("Display order (by PTS)")).toBeInTheDocument();
  });

  it("falls back to decode order when a frame has no PTS", () => {
    render(
      <BitrateGraphPanel
        frames={[gf(0, "I", 100, null), gf(1, "P", 100, null)]}
      />,
    );
    expect(
      screen.getByText("Decode order (PTS missing or repeated)"),
    ).toBeInTheDocument();
  });

  it("labels the x axis with frame numbers, or seconds when a frame rate is known", () => {
    const frames = Array.from({ length: 61 }, (_, i) => gf(i, "P", 100, i));
    const { container, rerender } = render(
      <BitrateGraphPanel frames={frames} />,
    );
    const ticks = () =>
      Array.from(container.querySelectorAll(".bitrate-axis-tick")).map(
        (el) => el.textContent,
      );
    expect(ticks()).toEqual(["#0", "#15", "#30", "#45", "#60"]);

    rerender(<BitrateGraphPanel frames={frames} frameRate={30} />);
    expect(ticks()).toEqual(["0.00s", "0.50s", "1.00s", "1.50s", "2.00s"]);
  });
});

describe("BitrateGraphPanel QP overlay (#635)", () => {
  const withQp = (g: GraphFrame, qp: number | null): GraphFrame => ({
    ...g,
    qp,
  });
  const qpFrames = () => [
    withQp(gf(0, "I", 9000, 0), 255),
    withQp(gf(1, "P", 3000, 1), 51),
    withQp(gf(2, "P", 2000, 2), null),
    withQp(gf(3, "P", 2500, 3), 100),
  ];
  const qpButton = () => screen.getByRole("button", { name: "QP" });

  it("offers no QP toggle when no frame has a QP", () => {
    render(<BitrateGraphPanel frames={[gf(0, "I", 9000, 0)]} />);
    expect(
      screen.queryByRole("button", { name: "QP" }),
    ).not.toBeInTheDocument();
  });

  it("is off by default and toggles the overlay and the right axis", () => {
    const { container } = render(<BitrateGraphPanel frames={qpFrames()} />);
    expect(qpButton()).toHaveAttribute("aria-pressed", "false");
    expect(screen.queryByTestId("qp-overlay")).not.toBeInTheDocument();
    expect(container.querySelector(".bitrate-qp-axis")).toBeNull();

    fireEvent.click(qpButton());
    expect(qpButton()).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByTestId("qp-overlay")).toBeInTheDocument();
    expect(
      [...container.querySelectorAll(".bitrate-qp-tick")].map(
        (e) => e.textContent,
      ),
    ).toEqual(["0", "128", "255"]);

    fireEvent.click(qpButton());
    expect(screen.queryByTestId("qp-overlay")).not.toBeInTheDocument();
  });

  it("keeps bars as frame size and cuts the line at a frame without QP", () => {
    const { container } = render(<BitrateGraphPanel frames={qpFrames()} />);
    fireEvent.click(qpButton());

    const bars = container.querySelectorAll<HTMLElement>(".bitrate-bar");
    expect(bars).toHaveLength(4);
    // Heights are still size / max size, not QP
    expect(bars[0].style.height).toBe("100%");
    expect(bars[1].style.height).toBe("33.3333%");
    // Frames 0-1 are one run; frame 2 (no QP) cuts; frame 3 is a lone tick
    const paths = [...container.querySelectorAll(".bitrate-qp-line")].map((p) =>
      p.getAttribute("d"),
    );
    expect(paths).toEqual(["M0.5 0L1.5 204", "M3.2 155L3.8 155"]);

    fireEvent.mouseEnter(bars[1]);
    expect(screen.getByText("base_q_idx: 51")).toBeInTheDocument();
  });

  it("combines with Smoothed: bars are smoothed, the line is not", () => {
    const { container } = render(<BitrateGraphPanel frames={qpFrames()} />);
    fireEvent.click(qpButton());
    const pathsBefore = [...container.querySelectorAll(".bitrate-qp-line")].map(
      (p) => p.getAttribute("d"),
    );
    const heightsBefore = [
      ...container.querySelectorAll<HTMLElement>(".bitrate-bar"),
    ].map((b) => b.style.height);

    fireEvent.click(screen.getByRole("button", { name: "Smoothed" }));

    const heightsAfter = [
      ...container.querySelectorAll<HTMLElement>(".bitrate-bar"),
    ].map((b) => b.style.height);
    expect(heightsAfter).not.toEqual(heightsBefore);
    expect(
      [...container.querySelectorAll(".bitrate-qp-line")].map((p) =>
        p.getAttribute("d"),
      ),
    ).toEqual(pathsBefore);
    expect(qpButton()).toHaveAttribute("aria-pressed", "true");
  });
});

describe("frameInfoToGraphFrame", () => {
  it("maps missing optional fields to null", () => {
    const info: FrameInfo = { frame_index: 4, frame_type: "B", size: 77 };
    expect(frameInfoToGraphFrame(info)).toEqual({
      frame_index: 4,
      frame_type: "B",
      size: 77,
      pts: null,
      ref_frames: null,
      temporal_id: null,
      qp: null,
    });
  });

  it("keeps present fields, including a PTS of 0", () => {
    const info: FrameInfo = {
      frame_index: 0,
      frame_type: "I",
      size: 10,
      pts: 0,
      ref_frames: [1, 2],
      temporal_id: 1,
      qp_avg: 85,
    };
    expect(frameInfoToGraphFrame(info)).toEqual({
      frame_index: 0,
      frame_type: "I",
      size: 10,
      pts: 0,
      ref_frames: [1, 2],
      temporal_id: 1,
      qp: 85,
    });
  });
});

describe("BitrateGraphPanel frame-type colours and counters (#707)", () => {
  it("counts by kind (KEY/IO as I, INTER as P, B_REF as B) and colours them from the theme", () => {
    const { container } = render(
      <BitrateGraphPanel
        frames={[
          gf(0, "KEY", 100, 0),
          gf(1, "IO", 100, 1),
          gf(2, "INTER", 100, 2),
          gf(3, "B_REF", 100, 3),
          gf(4, "SKIP", 100, 4),
        ]}
      />,
    );
    const stats = Array.from(container.querySelectorAll(".bitrate-stat"))
      .filter((el) =>
        ["I", "P", "B"].includes(
          el.querySelector(".stat-label")?.textContent ?? "",
        ),
      )
      .map((el) => [
        el.querySelector(".stat-label")?.textContent,
        el.querySelector(".stat-value")?.textContent,
        (el as HTMLElement).style.color,
      ]);
    expect(stats).toEqual([
      ["I", "2", "var(--frame-i)"],
      ["P", "1", "var(--frame-p)"],
      ["B", "1", "var(--frame-b)"],
    ]);
    const bars = Array.from(container.querySelectorAll(".bitrate-bar")).map(
      (el) => (el as HTMLElement).style.backgroundColor,
    );
    expect(bars).toEqual([
      "var(--frame-i)",
      "var(--frame-i)",
      "var(--frame-p)",
      "var(--frame-b)",
      "var(--frame-unknown)",
    ]);
  });

  it("legend lists I, P, B with the same colours as the bars", () => {
    const { container } = render(
      <BitrateGraphPanel frames={[gf(0, "I", 100, 0)]} />,
    );
    const legend = Array.from(
      container.querySelectorAll(".bitrate-legend-item"),
    ).map((el) => [
      el.textContent,
      (el.querySelector(".bitrate-legend-swatch") as HTMLElement | null)?.style
        .backgroundColor,
    ]);
    expect(legend).toEqual([
      ["I", "var(--frame-i)"],
      ["P", "var(--frame-p)"],
      ["B", "var(--frame-b)"],
    ]);
  });
});
