/**
 * Tests for DeblockingView component
 */

import { createRef } from "react";
import { describe, it, expect } from "vitest";
import { renderAct, screen } from "@/test/test-utils";
import { DeblockingView } from "../DeblockingView";
import type { FrameInfo } from "@/types/video";
import { muteBridgeUnavailableLogs } from "@/test/muteBridgeUnavailable";

// Use small dimensions (16x16) to keep SVG boundary count manageable (~6 elements)
// instead of 1920x1080 which generates ~65,000 elements per test.
const TEST_WIDTH = 16;
const TEST_HEIGHT = 16;

muteBridgeUnavailableLogs();

describe("DeblockingView", () => {
  const mockFrame: FrameInfo = {
    frame_index: 100,
    frame_type: "P",
    poc: 100,
    pts: 100,
    size: 25000,
    temporal_id: 0,
    spatial_id: 0,
    ref_frames: [99],
  };

  it("renders without crashing", async () => {
    await renderAct(
      <DeblockingView
        frame={mockFrame}
        width={TEST_WIDTH}
        height={TEST_HEIGHT}
        codec="hevc"
      />,
    );
    expect(screen.getByText("Loop Filter Parameters")).toBeInTheDocument();
  });

  it("has no card header: frame, type and codec are in the toolbar already (#711)", async () => {
    const { container } = await renderAct(
      <DeblockingView
        frame={mockFrame}
        width={TEST_WIDTH}
        height={TEST_HEIGHT}
        codec="hevc"
      />,
    );

    expect(screen.queryByText("Loop Filter")).toBeNull();
    expect(screen.queryByText("Frame 100")).toBeNull();
    expect(screen.queryByText("hevc")).toBeNull();
    // the picture is the view's first child, so it starts at the top of the player area
    const view = container.querySelector(".deblocking-view");
    expect(view?.firstElementChild?.className).toBe("deblocking-visualization");
    expect(view?.firstElementChild?.firstElementChild?.className).toBe(
      "deblocking-canvas-container",
    );
  });

  it("draws the picture at the player's zoom, keeping the frame's coordinate space (#952)", async () => {
    const ref = createRef<HTMLDivElement>();
    const { container } = await renderAct(
      <DeblockingView
        frame={mockFrame}
        width={TEST_WIDTH}
        height={TEST_HEIGHT}
        codec="av1"
        zoom={2.5}
        containerRef={ref}
      />,
    );
    const svg = container.querySelector("svg.deblocking-canvas")!;
    expect(svg.getAttribute("width")).toBe("40");
    expect(svg.getAttribute("height")).toBe("40");
    expect(svg.getAttribute("viewBox")).toBe("0 0 16 16");
    // The player's fit zoom measures this box.
    expect(ref.current?.className).toBe("deblocking-canvas-container");
  });

  it("defaults to 100% without a zoom", async () => {
    const { container } = await renderAct(
      <DeblockingView
        frame={mockFrame}
        width={TEST_WIDTH}
        height={TEST_HEIGHT}
        codec="av1"
      />,
    );
    const svg = container.querySelector("svg.deblocking-canvas")!;
    expect(svg.getAttribute("width")).toBe("16");
  });

  it("displays deblocking statistics", async () => {
    await renderAct(
      <DeblockingView
        frame={mockFrame}
        width={TEST_WIDTH}
        height={TEST_HEIGHT}
        codec="hevc"
      />,
    );

    // counts are in 4-sample edge segments, split by the largest filter an edge allows
    expect(screen.getByText(/Edge segments:/)).toBeInTheDocument();
    expect(screen.getByText(/^Filtered:$/)).toBeInTheDocument();
    expect(screen.getByText(/Up to 16 samples:/)).toBeInTheDocument();
    expect(screen.getByText(/Up to 8 samples:/)).toBeInTheDocument();
    expect(screen.getByText(/Up to 4 samples:/)).toBeInTheDocument();
    expect(screen.getByText(/Not filtered:/)).toBeInTheDocument();
  });

  it("displays deblocking parameters", async () => {
    await renderAct(
      <DeblockingView
        frame={mockFrame}
        width={TEST_WIDTH}
        height={TEST_HEIGHT}
        codec="hevc"
      />,
    );

    expect(screen.getByText("Loop Filter Parameters")).toBeInTheDocument();
    expect(screen.getByText(/Level \(Y vert\/horz\):/)).toBeInTheDocument();
    expect(screen.getByText(/Level \(U \/ V\):/)).toBeInTheDocument();
    expect(screen.getByText(/Sharpness:/)).toBeInTheDocument();
  });

  it("displays codec-specific notes for AV1", async () => {
    await renderAct(
      <DeblockingView
        frame={mockFrame}
        width={TEST_WIDTH}
        height={TEST_HEIGHT}
        codec="AV1"
      />,
    );

    expect(
      screen.getByText(/AV1.*CDEF.*Loop Restoration/i),
    ).toBeInTheDocument();
  });

  it("displays codec-specific notes for HEVC", async () => {
    await renderAct(
      <DeblockingView
        frame={mockFrame}
        width={TEST_WIDTH}
        height={TEST_HEIGHT}
        codec="HEVC"
      />,
    );

    expect(screen.getByText(/HEVC.*8x8 block boundaries/i)).toBeInTheDocument();
  });

  it("displays codec-specific notes for lowercase codec strings too (real activeCodec value from the sidecar is lowercase, e.g. 'hevc' not 'HEVC')", async () => {
    await renderAct(
      <DeblockingView
        frame={mockFrame}
        width={TEST_WIDTH}
        height={TEST_HEIGHT}
        codec="hevc"
      />,
    );

    expect(screen.getByText(/HEVC.*8x8 block boundaries/i)).toBeInTheDocument();
  });

  it("displays legend", async () => {
    await renderAct(
      <DeblockingView
        frame={mockFrame}
        width={TEST_WIDTH}
        height={TEST_HEIGHT}
        codec="HEVC"
      />,
    );

    // AV1 has no boundary strength (that is HEVC): edges are colored by filter length
    expect(screen.getByText("Up to 16-sample filter")).toBeInTheDocument();
    expect(screen.getByText("Up to 8-sample filter")).toBeInTheDocument();
    expect(screen.getByText("Up to 4-sample filter")).toBeInTheDocument();
    expect(screen.getByText("Considered, not filtered")).toBeInTheDocument();
    expect(screen.queryByText(/BS \d/)).toBeNull();
  });

  it("handles null frame gracefully", async () => {
    await renderAct(
      <DeblockingView
        frame={null}
        width={TEST_WIDTH}
        height={TEST_HEIGHT}
        codec="hevc"
      />,
    );

    expect(screen.getByText("No frame selected")).toBeInTheDocument();
  });
});
