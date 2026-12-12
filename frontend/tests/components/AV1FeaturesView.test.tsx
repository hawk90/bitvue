/**
 * Tests for AV1FeaturesView component
 */

import { createRef } from "react";
import { describe, it, expect, vi, beforeEach } from "vitest";
import { act, screen, waitFor } from "@testing-library/react";
import { renderAct } from "@/test/test-utils";
import {
  AV1FeaturesView,
  averageOrNull,
  formatAverage,
  cdefBlockColor,
} from "../AV1FeaturesView";
import type { FrameInfo } from "@/types/video";
import type { Av1FeaturesWireResult } from "../../services/electronBridgeService";

// AV1FeaturesView fetches real data via getAv1Features (real Electron bridge call, not a Tauri
// invoke) -- unmocked, that call throws synchronously in jsdom (`window.bitvue` doesn't exist),
// which the component's .catch() only resets cdefBlocks/restorationUnits for, leaving
// filmGrain/superRes permanently null -- so their sections (guarded by `showX && stateX`, unlike
// CDEF/LoopRestoration which render unconditionally once `showX` is true) could never render
// under any test in this file, real bug or not. Mock the bridge module directly with a
// realistic resolved response instead of faking `window.bitvue`.
const mockGetAv1Features =
  vi.fn<(frameIndex: number) => Promise<Av1FeaturesWireResult>>();

vi.mock("../../services/electronBridgeService", () => ({
  getAv1Features: (frameIndex: number) => mockGetAv1Features(frameIndex),
}));

const mockWireResult: Av1FeaturesWireResult = {
  frame_index: 100,
  cdef: {
    width: 64,
    height: 64,
    block_size: 8,
    blocks: [{ x: 0, y: 0, size: 8, direction: 2, strength: 4 }],
    damping: 3,
    y_primary_strength: 4,
    y_secondary_strength: 1,
  },
  loop_restoration: {
    width: 64,
    height: 64,
    unit_size: 32,
    y_type: 1,
    units: [{ x: 0, y: 0, size: 32, restoration_type: 1 }],
  },
  film_grain: {
    enabled: true,
    seed: 42,
    scaling_shift: 8,
    ar_coeff_lag: 3,
    chroma_scaling_from_luma: false,
    overlap: true,
  },
  super_resolution: {
    enabled: true,
    scale_denominator: 12,
    upscaled_width: 128,
    upscaled_height: 128,
  },
};

describe("AV1FeaturesView", () => {
  const mockFrame: FrameInfo = {
    frame_index: 100,
    frame_type: "P",
    poc: 100,
    pts: 100,
    size: 25000,
    temporal_id: 1,
    spatial_id: 0,
    ref_frames: [99, 101],
  };

  beforeEach(() => {
    mockGetAv1Features.mockReset();
    mockGetAv1Features.mockResolvedValue(mockWireResult);
  });

  it("renders without crashing", async () => {
    await renderAct(
      <AV1FeaturesView frame={mockFrame} width={64} height={64} />,
    );
    expect(screen.getByText("AV1 Advanced Features")).toBeInTheDocument();
  });

  it("displays frame information", async () => {
    await renderAct(
      <AV1FeaturesView frame={mockFrame} width={64} height={64} />,
    );

    expect(screen.getByText("Frame 100")).toBeInTheDocument();
    expect(screen.getByText("P")).toBeInTheDocument();
  });

  it("displays CDEF section when enabled", async () => {
    await renderAct(
      <AV1FeaturesView
        frame={mockFrame}
        width={64}
        height={64}
        showCdef={true}
      />,
    );

    expect(
      screen.getByText("CDEF (Constrained Directional Enhancement Filter)"),
    ).toBeInTheDocument();
    expect(screen.getByText(/Blocks:/)).toBeInTheDocument();
  });

  it("displays Loop Restoration section when enabled", async () => {
    await renderAct(
      <AV1FeaturesView
        frame={mockFrame}
        width={64}
        height={64}
        showLoopRestoration={true}
      />,
    );

    expect(screen.getByText("Loop Restoration")).toBeInTheDocument();
  });

  it("displays Film Grain section when enabled", async () => {
    await renderAct(
      <AV1FeaturesView
        frame={mockFrame}
        width={64}
        height={64}
        showFilmGrain={true}
      />,
    );

    await waitFor(() =>
      expect(screen.getByText("Film Grain Synthesis")).toBeInTheDocument(),
    );
  });

  it("displays Super Resolution section when enabled", async () => {
    await renderAct(
      <AV1FeaturesView
        frame={mockFrame}
        width={64}
        height={64}
        showSuperRes={true}
      />,
    );

    await waitFor(() =>
      expect(screen.getByText("Super Resolution")).toBeInTheDocument(),
    );
  });

  it("displays film grain parameters", async () => {
    await renderAct(
      <AV1FeaturesView
        frame={mockFrame}
        width={64}
        height={64}
        showFilmGrain={true}
      />,
    );

    await waitFor(() => expect(screen.getByText(/Seed:/)).toBeInTheDocument());
    expect(screen.getByText(/AR Coeff Lag:/)).toBeInTheDocument();
  });

  it("displays legend", async () => {
    await renderAct(
      <AV1FeaturesView frame={mockFrame} width={64} height={64} />,
    );

    expect(screen.getByText(/CDEF Direction/)).toBeInTheDocument();
    expect(screen.getByText(/Wiener Filter/)).toBeInTheDocument();
    expect(screen.getByText(/SgrProj Filter/)).toBeInTheDocument();
  });

  it("draws both maps at the player's zoom; the fit measures the first map's box (#962)", async () => {
    const ref = createRef<HTMLDivElement>();
    const { container } = await renderAct(
      <AV1FeaturesView
        frame={mockFrame}
        width={64}
        height={64}
        zoom={2.5}
        containerRef={ref}
      />,
    );
    const boxes = container.querySelectorAll(".av1-features-visualization");
    expect(boxes).toHaveLength(2);
    for (const box of boxes) {
      const svg = box.querySelector("svg")!;
      expect(svg.getAttribute("width")).toBe("160");
      expect(svg.getAttribute("height")).toBe("160");
      expect(svg.getAttribute("viewBox")).toBe("0 0 64 64");
    }
    expect(ref.current).toBe(boxes[0]);
  });

  it("with CDEF hidden, the fit measures the loop restoration map's box", async () => {
    const ref = createRef<HTMLDivElement>();
    const { container } = await renderAct(
      <AV1FeaturesView
        frame={mockFrame}
        width={64}
        height={64}
        showCdef={false}
        containerRef={ref}
      />,
    );
    const boxes = container.querySelectorAll(".av1-features-visualization");
    expect(boxes).toHaveLength(1);
    expect(ref.current).toBe(boxes[0]);
    // no zoom: 100%
    expect(boxes[0].querySelector("svg")!.getAttribute("width")).toBe("64");
  });

  it("handles null frame gracefully", async () => {
    await renderAct(<AV1FeaturesView frame={null} width={64} height={64} />);

    expect(screen.getByText("No frame selected")).toBeInTheDocument();
  });

  describe("frames without CDEF (#980)", () => {
    const noCdef: Av1FeaturesWireResult = {
      ...mockWireResult,
      frame_index: 0,
      cdef: null,
    };
    const statValue = (label: string) =>
      screen.getByText(label).nextElementSibling!.textContent;

    it("shows Avg Strength as a dash, CDEF disabled, and no NaN anywhere", async () => {
      mockGetAv1Features.mockResolvedValue(noCdef);
      const ref = createRef<HTMLDivElement>();
      const { container } = await renderAct(
        <AV1FeaturesView
          frame={{ ...mockFrame, frame_index: 0 }}
          width={64}
          height={64}
          containerRef={ref}
        />,
      );
      await waitFor(() =>
        expect(
          screen.getByText("CDEF disabled for this frame"),
        ).toBeInTheDocument(),
      );
      expect(statValue("Blocks:")).toBe("0");
      expect(statValue("Avg Strength:")).toBe("—");
      expect(statValue("CDEF:")).toBe("disabled");
      expect(container.textContent).not.toMatch(/NaN/);
      // The CDEF box stays (the fit measures it), with the notice instead of an empty map.
      const boxes = container.querySelectorAll(".av1-features-visualization");
      expect(ref.current).toBe(boxes[0]);
      expect(boxes[0].querySelector("svg")).toBeNull();
    });

    it("CDEF on with zero blocks is not 'disabled' but still has no average", async () => {
      mockGetAv1Features.mockResolvedValue({
        ...mockWireResult,
        cdef: { ...mockWireResult.cdef!, blocks: [] },
      });
      const { container } = await renderAct(
        <AV1FeaturesView frame={mockFrame} width={64} height={64} />,
      );
      await waitFor(() => expect(statValue("Avg Strength:")).toBe("—"));
      expect(screen.queryByText("CDEF:")).toBeNull();
      expect(
        container.querySelector(".av1-features-visualization svg"),
      ).not.toBeNull();
      expect(container.textContent).not.toMatch(/NaN/);
    });

    it("one block: its own strength", async () => {
      await renderAct(
        <AV1FeaturesView frame={mockFrame} width={64} height={64} />,
      );
      await waitFor(() => expect(statValue("Avg Strength:")).toBe("4.00"));
      expect(statValue("Blocks:")).toBe("1");
    });

    it("moving to a frame without CDEF clears the previous frame's blocks", async () => {
      mockGetAv1Features.mockImplementation(async (i) =>
        i === 0 ? noCdef : mockWireResult,
      );
      const { rerender } = await renderAct(
        <AV1FeaturesView frame={mockFrame} width={64} height={64} />,
      );
      await waitFor(() => expect(statValue("Blocks:")).toBe("1"));
      await act(async () => {
        rerender(
          <AV1FeaturesView
            frame={{ ...mockFrame, frame_index: 0 }}
            width={64}
            height={64}
          />,
        );
      });
      await waitFor(() => expect(statValue("Blocks:")).toBe("0"));
      expect(statValue("Avg Strength:")).toBe("—");
    });

    it("moving to a frame without film grain / super-res clears them", async () => {
      mockGetAv1Features.mockImplementation(async (i) =>
        i === 0
          ? { ...noCdef, film_grain: null, super_resolution: null }
          : mockWireResult,
      );
      const { rerender } = await renderAct(
        <AV1FeaturesView frame={mockFrame} width={64} height={64} />,
      );
      await waitFor(() =>
        expect(screen.getByText(/Seed:/)).toBeInTheDocument(),
      );
      await act(async () => {
        rerender(
          <AV1FeaturesView
            frame={{ ...mockFrame, frame_index: 0 }}
            width={64}
            height={64}
          />,
        );
      });
      await waitFor(() => expect(screen.queryByText(/Seed:/)).toBeNull());
      expect(
        screen.getByText(/does not use film grain synthesis/),
      ).toBeInTheDocument();
    });
  });

  it("CDEF legend: one solid swatch per direction, no gradient", async () => {
    const { container } = await renderAct(
      <AV1FeaturesView frame={mockFrame} width={64} height={64} />,
    );
    const steps = container.querySelectorAll<HTMLElement>(
      ".av1-features-legend-step",
    );
    expect(steps).toHaveLength(8);
    for (const step of steps) {
      expect(step.style.background).not.toMatch(/gradient/);
      expect(step.style.background).not.toBe("");
    }
    expect(container.innerHTML).not.toMatch(/gradient\(/);
  });
});

describe("AV1FeaturesView helpers", () => {
  it("averageOrNull: empty -> null, one -> itself, many -> mean", () => {
    expect(averageOrNull([])).toBeNull();
    expect(averageOrNull([7])).toBe(7);
    expect(averageOrNull([1, 2, 3, 6])).toBe(3);
    expect(averageOrNull([0, 0])).toBe(0);
  });

  it("formatAverage: dash for empty, two decimals otherwise", () => {
    expect(formatAverage([])).toBe("—");
    expect(formatAverage([4])).toBe("4.00");
    expect(formatAverage([1, 2])).toBe("1.50");
  });

  it("cdefBlockColor: hue from direction, lightness from strength", () => {
    expect(cdefBlockColor(0, 0)).toBe("hsl(0, 70%, 30%)");
    expect(cdefBlockColor(4, 8)).toBe("hsl(180, 70%, 50%)");
    expect(cdefBlockColor(7, 16)).toBe("hsl(315, 70%, 70%)");
  });
});
