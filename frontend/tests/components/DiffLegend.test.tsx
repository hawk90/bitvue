/**
 * #715: the difference-map legend showed a black "Low" and a white "High" line while the map is
 * coloured blue-green -> yellow -> red. The legend stops now come from the map's own colour
 * function: a map cell whose difference equals a stop's value has exactly that stop's colour.
 */
import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, act } from "@testing-library/react";
import { diffColor, diffLegendStops, formatDiffValue } from "@/utils/diffColor";
import type { FrameInfo } from "@/types/video";

const { getDiffFrame } = vi.hoisted(() => ({ getDiffFrame: vi.fn() }));
vi.mock("@/services/electronBridgeService", () => ({ getDiffFrame }));

import DiffOverlay from "@/components/CompareWorkspace/DiffOverlay";

const frame = (i: number, extra: Partial<FrameInfo> = {}): FrameInfo =>
  ({ frame_index: i, frame_type: "P", size: 100, ...extra }) as FrameInfo;
/** A colour as the DOM stores it in a style (jsdom, like browsers, rounds alpha to a byte), so
 *  an SVG fill attribute and a swatch's style compare on equal terms. */
const norm = (c: string) => {
  const el = document.createElement("span");
  el.style.backgroundColor = c;
  return el.style.backgroundColor.replace(/\s+/g, "");
};

function heatmap(values: number[], mode: "abs" | "signed" = "abs") {
  return {
    frame_width: values.length * 2,
    frame_height: 2,
    heatmap_width: values.length,
    heatmap_height: 1,
    values,
    mode,
    min_value: Math.min(...values),
    max_value: Math.max(...values),
  };
}

function rendered() {
  const fills = Array.from(document.querySelectorAll(".diff-canvas rect")).map(
    (r) => norm(r.getAttribute("fill")!),
  );
  const swatches = screen
    .getAllByTestId("diff-legend-swatch")
    .map((s) => norm(s.style.backgroundColor));
  const labels = screen
    .getAllByRole("listitem")
    .map((li) => li.textContent!.trim());
  return { fills, swatches, labels };
}

describe("diffLegendStops", () => {
  it("each stop is the map colour at its value", () => {
    for (const max of [1, 7.5, 51, 128.3, 255]) {
      const stops = diffLegendStops(max);
      expect(stops).toHaveLength(5);
      expect(stops[0].value).toBe(0);
      expect(stops[4].value).toBeCloseTo(max, 10);
      for (const s of stops) expect(s.color).toBe(diffColor(s.value, max));
    }
  });

  it("low and high stops are not the old black/white", () => {
    const stops = diffLegendStops(100);
    expect(stops[0].color).toBe("rgba(0,100,20,0.3)");
    expect(stops[4].color).toBe("rgba(255,0,0,0.775)");
    expect(stops[2].color).toBe("rgba(255,220,0,0.55)");
  });

  it("no difference at all: one flat stop, the colour of the flat map", () => {
    expect(diffLegendStops(0)).toEqual([{ value: 0, color: diffColor(0, 0) }]);
  });

  it("diffColor is monotone in red and opacity along the scale", () => {
    const parse = (c: string) => c.match(/[\d.]+/g)!.map(Number);
    let prev = parse(diffColor(0, 100));
    for (let v = 1; v <= 100; v++) {
      const cur = parse(diffColor(v, 100));
      expect(cur[0]).toBeGreaterThanOrEqual(prev[0]);
      expect(cur[3]).toBeGreaterThanOrEqual(prev[3]);
      prev = cur;
    }
    // Sign does not matter, and values past max clamp to the top colour.
    expect(diffColor(-40, 100)).toBe(diffColor(40, 100));
    expect(diffColor(250, 100)).toBe(diffColor(100, 100));
  });

  it("labels: whole numbers from 10 up, one decimal below", () => {
    expect(formatDiffValue(32.075, 128.3)).toBe("32");
    expect(formatDiffValue(0.25, 1)).toBe("0.3");
  });
});

describe("DiffOverlay legend matches the map (#715)", () => {
  beforeEach(() => {
    getDiffFrame.mockReset();
  });

  it("pixel heatmap: a cell at each stop value has exactly that swatch's colour", async () => {
    getDiffFrame.mockResolvedValue(heatmap([0, 25, 50, 75, 100]));
    render(<DiffOverlay frameA={frame(7)} frameB={frame(0)} mode="abs" />);
    await act(async () => {});
    const { fills, swatches, labels } = rendered();
    expect(swatches).toEqual(fills);
    expect(labels).toEqual(["0", "25", "50", "75", "100"]);
    expect(swatches).not.toContain("#000");
    expect(swatches).not.toContain("#fff");
  });

  it("sampled values between stops fall between neighbouring stop colours (same function)", async () => {
    getDiffFrame.mockResolvedValue(heatmap([0, 10, 60, 90, 120]));
    render(<DiffOverlay frameA={frame(1)} frameB={frame(2)} mode="abs" />);
    await act(async () => {});
    const { fills, labels } = rendered();
    expect(fills).toEqual(
      [0, 10, 60, 90, 120].map((v) => norm(diffColor(v, 120))),
    );
    expect(labels).toEqual(["0", "30", "60", "90", "120"]);
  });

  it("subtraction map: the legend is labelled as a magnitude and matches |delta| colours", async () => {
    getDiffFrame.mockResolvedValue(heatmap([-100, -50, 0, 50, 100], "signed"));
    render(<DiffOverlay frameA={frame(1)} frameB={frame(2)} mode="signed" />);
    await act(async () => {});
    expect(screen.getByText("|Δ|")).toBeInTheDocument();
    const { fills, swatches } = rendered();
    expect(fills[0]).toBe(fills[4]);
    expect(fills[0]).toBe(swatches[4]);
    expect(fills[2]).toBe(swatches[0]);
  });

  it("all-zero heatmap (identical frames): the map and the legend use the same colour", async () => {
    getDiffFrame.mockResolvedValue(heatmap([0, 0, 0, 0]));
    render(<DiffOverlay frameA={frame(0)} frameB={frame(0)} mode="abs" />);
    await act(async () => {});
    const { fills, swatches } = rendered();
    // maxDelta clamps to 1, so zero cells are the scale's low end.
    expect(new Set(fills)).toEqual(new Set([swatches[0]]));
  });

  it("QP-delta fallback: legend spans the QP delta range with the same colours", async () => {
    getDiffFrame.mockImplementation(() =>
      Promise.reject(new Error("no workspace")),
    );
    const qp = (vals: number[]) => ({
      qp: vals,
      grid_w: vals.length,
      grid_h: 1,
      block_w: 8,
      block_h: 8,
    });
    render(
      <DiffOverlay
        frameA={frame(0, { qp_grid: qp([20, 20, 20]) } as Partial<FrameInfo>)}
        frameB={frame(1, { qp_grid: qp([20, 24, 28]) } as Partial<FrameInfo>)}
        mode="abs"
      />,
    );
    await act(async () => {});
    const { fills, swatches, labels } = rendered();
    expect(labels).toEqual(["0.0", "2.0", "4.0", "6.0", "8.0"]);
    expect(fills[0]).toBe(swatches[0]);
    expect(fills[1]).toBe(swatches[2]);
    expect(fills[2]).toBe(swatches[4]);
  });
});
