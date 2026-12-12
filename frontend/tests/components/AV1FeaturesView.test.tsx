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
} from "../AV1FeaturesView";
import { CDEF_SET_COLORS } from "@/utils/av1Cdef";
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
    damping: 3,
    cdef_bits: 1,
    strengths: [
      { y_primary: 4, y_secondary: 1, uv_primary: 2, uv_secondary: 0 },
      { y_primary: 9, y_secondary: 4, uv_primary: 0, uv_secondary: 2 },
    ],
    blocks: [{ x: 0, y: 0, size: 8, cdef_idx: 0, skip: false }],
    block_status: "complete",
    provenance: "verified",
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

    await waitFor(() =>
      expect(screen.getByText("CDEF set 0: Y 4/1, UV 2/0")).toBeInTheDocument(),
    );
    expect(screen.getByText("CDEF set 1: Y 9/4, UV 0/2")).toBeInTheDocument();
    expect(screen.getByText(/CDEF skipped/)).toBeInTheDocument();
    expect(screen.queryByText(/Direction 0-7/)).toBeNull();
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

    it("shows the average primary as a dash, CDEF disabled, and no NaN anywhere", async () => {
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
      expect(statValue("Avg Y Pri (filtered):")).toBe("—");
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
      await waitFor(() => expect(statValue("Avg Y Pri (filtered):")).toBe("—"));
      expect(screen.queryByText("CDEF:")).toBeNull();
      expect(
        container.querySelector(".av1-features-visualization svg"),
      ).not.toBeNull();
      expect(container.textContent).not.toMatch(/NaN/);
    });

    it("one block: the primary of its set", async () => {
      await renderAct(
        <AV1FeaturesView frame={mockFrame} width={64} height={64} />,
      );
      await waitFor(() =>
        expect(statValue("Avg Y Pri (filtered):")).toBe("4.00"),
      );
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
      expect(statValue("Avg Y Pri (filtered):")).toBe("—");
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

  describe("per-block CDEF data (#983)", () => {
    const statValue = (label: string) =>
      screen.getByText(label).nextElementSibling!.textContent;
    const fourBlocks: Av1FeaturesWireResult = {
      ...mockWireResult,
      cdef: {
        ...mockWireResult.cdef!,
        blocks: [
          { x: 0, y: 0, size: 8, cdef_idx: 0, skip: false },
          { x: 8, y: 0, size: 8, cdef_idx: 1, skip: false },
          { x: 0, y: 8, size: 8, cdef_idx: 1, skip: true },
          { x: 8, y: 8, size: 8, cdef_idx: -1, skip: true },
        ],
      },
    };

    it("counts filtered and skipped blocks and averages the primaries of the filtered ones", async () => {
      mockGetAv1Features.mockResolvedValue(fourBlocks);
      await renderAct(
        <AV1FeaturesView frame={mockFrame} width={64} height={64} />,
      );
      await waitFor(() => expect(statValue("Blocks:")).toBe("4"));
      expect(statValue("Filtered:")).toBe("2");
      expect(statValue("Skipped:")).toBe("2");
      // sets 0 (4) and 1 (9): the skipped block of set 1 does not count
      expect(statValue("Avg Y Pri (filtered):")).toBe("6.50");
    });

    it("colours each block by its state and set, with a hover saying so and no direction", async () => {
      mockGetAv1Features.mockResolvedValue(fourBlocks);
      const { container } = await renderAct(
        <AV1FeaturesView frame={mockFrame} width={64} height={64} />,
      );
      await waitFor(() =>
        expect(
          container.querySelectorAll(".av1-features-visualization rect"),
        ).not.toHaveLength(0),
      );
      const rects = [
        ...container
          .querySelectorAll(".av1-features-visualization")[0]
          .querySelectorAll("rect"),
      ];
      expect(rects).toHaveLength(4);
      expect(rects[0].getAttribute("fill")).toBe(CDEF_SET_COLORS[0]);
      expect(rects[1].getAttribute("fill")).toBe(CDEF_SET_COLORS[1]);
      expect(rects[2].getAttribute("fill")).not.toBe(CDEF_SET_COLORS[1]);
      expect(rects[3].getAttribute("fill")).not.toBe(
        rects[2].getAttribute("fill"),
      );
      const titles = rects.map((r) => r.querySelector("title")!.textContent);
      expect(titles[0]).toContain("Strength set 0 (Y 4/1, UV 2/0)");
      expect(titles[2]).toContain("Skipped: not filtered");
      expect(titles[3]).toContain("No strength set");
      expect(container.innerHTML).not.toMatch(/Direction: \d/);
      expect(
        screen.getByText(/Direction and variance are not shown/),
      ).toBeInTheDocument();
    });

    it("unavailable blocks: a notice instead of the map, frame-level sets still in the legend", async () => {
      mockGetAv1Features.mockResolvedValue({
        ...mockWireResult,
        cdef: {
          ...mockWireResult.cdef!,
          blocks: [],
          block_status: "unavailable",
          provenance: null,
        },
      });
      const { container } = await renderAct(
        <AV1FeaturesView frame={mockFrame} width={64} height={64} />,
      );
      await waitFor(() =>
        expect(
          screen.getByText(/Per-block CDEF data is unavailable/),
        ).toBeInTheDocument(),
      );
      const boxes = container.querySelectorAll(".av1-features-visualization");
      expect(boxes[0].querySelector("svg")).toBeNull();
      expect(screen.getByText("CDEF set 1: Y 9/4, UV 0/2")).toBeInTheDocument();
      expect(screen.queryByText("CDEF:")).toBeNull();
    });

    it("partial blocks: the map plus a note that the decode stopped", async () => {
      mockGetAv1Features.mockResolvedValue({
        ...fourBlocks,
        cdef: { ...fourBlocks.cdef!, block_status: "partial" },
      });
      const { container } = await renderAct(
        <AV1FeaturesView frame={mockFrame} width={64} height={64} />,
      );
      await waitFor(() =>
        expect(screen.getByText(/stopped part-way/)).toBeInTheDocument(),
      );
      expect(
        container
          .querySelectorAll(".av1-features-visualization")[0]
          .querySelectorAll("rect"),
      ).toHaveLength(4);
    });

    it("CDEF legend: one solid swatch per set of the frame, no gradient", async () => {
      const { container } = await renderAct(
        <AV1FeaturesView frame={mockFrame} width={64} height={64} />,
      );
      await waitFor(() =>
        expect(screen.getByText(/CDEF set 1/)).toBeInTheDocument(),
      );
      const boxes = container.querySelectorAll<HTMLElement>(
        ".av1-features-legend-box",
      );
      // 2 sets + skipped + no set, then the three loop-restoration boxes
      expect(boxes).toHaveLength(7);
      expect(boxes[0].style.background).toBe(CDEF_SET_COLORS[0]);
      for (const box of boxes) {
        expect(box.style.background).not.toMatch(/gradient/);
        expect(box.style.background).not.toBe("");
      }
      expect(container.innerHTML).not.toMatch(/gradient\(/);
    });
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
});
