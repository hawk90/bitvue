/**
 * Tests for ResidualsView component
 */

import { createRef } from "react";
import { describe, it, expect, vi, beforeEach } from "vitest";
import { renderAct, screen, waitFor } from "@/test/test-utils";
import { ResidualsView } from "../ResidualsView";
import type { FrameInfo } from "@/types/video";
import type { ResidualAnalysisWireResult } from "../../services/electronBridgeService";

// ResidualsView fetches real data via getResidualAnalysis -- unmocked, that call throws in jsdom
// (no window.bitvue), and the .catch() leaves coefficientStats permanently null, so the
// Non-Zero/Zero Coeffs stats (guarded by `coefficientStats &&`) never render. Mock the bridge
// module directly with a realistic resolved response, same pattern as AV1FeaturesView.test.tsx.
const mockGetResidualAnalysis =
  vi.fn<(frameIndex: number) => Promise<ResidualAnalysisWireResult>>();

vi.mock("../../services/electronBridgeService", () => ({
  getResidualAnalysis: (frameIndex: number) =>
    mockGetResidualAnalysis(frameIndex),
}));

const mockWireResult: ResidualAnalysisWireResult = {
  frame_index: 100,
  width: 1920,
  height: 1080,
  coefficient_stats: {
    min: 0,
    max: 64,
    mean: 8.5,
    variance: 12.2,
    energy: 4096,
    zero_count: 120,
    non_zero_count: 80,
  },
  block_residuals: [
    {
      x: 0,
      y: 0,
      width: 8,
      height: 8,
      energy: 32,
      max_coeff: 12,
      non_zeros: 5,
    },
  ],
};

describe("ResidualsView", () => {
  beforeEach(() => {
    mockGetResidualAnalysis.mockReset();
    mockGetResidualAnalysis.mockResolvedValue(mockWireResult);
  });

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
      <ResidualsView frame={mockFrame} width={1920} height={1080} />,
    );
    expect(screen.getByText("Residuals Analysis")).toBeInTheDocument();
  });

  it("displays frame information", async () => {
    await renderAct(
      <ResidualsView frame={mockFrame} width={1920} height={1080} />,
    );

    expect(screen.getByText("Frame 100")).toBeInTheDocument();
    expect(screen.getByText("P")).toBeInTheDocument();
  });

  it("displays coefficient statistics", async () => {
    await renderAct(
      <ResidualsView frame={mockFrame} width={1920} height={1080} />,
    );

    await waitFor(() =>
      expect(screen.getByText(/Non-Zero Coeffs:/)).toBeInTheDocument(),
    );
    // Use exact text to avoid matching "Non-Zero Coeffs:" with /Zero Coeffs:/
    expect(screen.getByText("Zero Coeffs:")).toBeInTheDocument();
  });

  it("renders heatmap view when showHeatmap is true", async () => {
    await renderAct(
      <ResidualsView
        frame={mockFrame}
        width={1920}
        height={1080}
        showHeatmap={true}
        showHistogram={false}
      />,
    );

    expect(screen.getByText("Residual Energy Heatmap")).toBeInTheDocument();
  });

  it("renders histogram view when showHistogram is true", async () => {
    await renderAct(
      <ResidualsView
        frame={mockFrame}
        width={1920}
        height={1080}
        showHeatmap={false}
        showHistogram={true}
      />,
    );

    expect(screen.getByText("Coefficient Distribution")).toBeInTheDocument();
  });

  it("renders both views when both are enabled", async () => {
    await renderAct(
      <ResidualsView
        frame={mockFrame}
        width={1920}
        height={1080}
        showHeatmap={true}
        showHistogram={true}
      />,
    );

    expect(screen.getByText("Residual Energy Heatmap")).toBeInTheDocument();
    expect(screen.getByText("Coefficient Distribution")).toBeInTheDocument();
  });

  it("draws the heatmap at the player's zoom in the box the fit measures (#962)", async () => {
    const ref = createRef<HTMLDivElement>();
    const { container } = await renderAct(
      <ResidualsView
        frame={mockFrame}
        width={320}
        height={240}
        zoom={0.5}
        containerRef={ref}
      />,
    );
    const svg = container.querySelector("svg.residuals-heatmap")!;
    expect(svg.getAttribute("width")).toBe("160");
    expect(svg.getAttribute("height")).toBe("120");
    // block coordinates stay in frame pixels
    expect(svg.getAttribute("viewBox")).toBe("0 0 320 240");
    expect(ref.current?.className).toBe("residuals-heatmap-container");
    // the heatmap is the view's first child, so it starts at the top of the player area (#711)
    const view = container.querySelector(".residuals-view");
    expect(view?.firstElementChild?.className).toBe(
      "residuals-heatmap-section",
    );
    expect(view?.firstElementChild?.firstElementChild).toBe(ref.current);
  });

  it("defaults to 100% without a zoom", async () => {
    const { container } = await renderAct(
      <ResidualsView frame={mockFrame} width={320} height={240} />,
    );
    const svg = container.querySelector("svg.residuals-heatmap")!;
    expect(svg.getAttribute("width")).toBe("320");
    expect(svg.getAttribute("height")).toBe("240");
  });

  it("handles null frame gracefully", async () => {
    await renderAct(<ResidualsView frame={null} width={1920} height={1080} />);

    expect(screen.getByText("No frame selected")).toBeInTheDocument();
  });

  it("displays heatmap color scale legend", async () => {
    await renderAct(
      <ResidualsView
        frame={mockFrame}
        width={1920}
        height={1080}
        showHeatmap={true}
      />,
    );

    expect(screen.getByText("Low")).toBeInTheDocument();
    expect(screen.getByText("High")).toBeInTheDocument();
  });
});
