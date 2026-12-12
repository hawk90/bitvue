/**
 * ApsTab / ProbsTab / QmTab with data present but empty, null data, and the branches the
 * basic CodecSpecificTabs.test.tsx leaves out: APS entry counts and unknown types, VP9 key vs
 * inter frames and probability bar widths at 0/255, QM intra/inter filters, flat vs non-flat
 * matrices and the 4x4..32x32 cell sizes.
 */
import { describe, it, expect } from "vitest";
import { render, screen, fireEvent } from "@/test/test-utils";
import { ApsTab } from "@/components/panels/SyntaxDetailPanel/ApsTab";
import { ProbsTab } from "@/components/panels/SyntaxDetailPanel/ProbsTab";
import { QmTab } from "@/components/panels/SyntaxDetailPanel/QmTab";

describe("ApsTab", () => {
  it("null data is the unavailable state", () => {
    render(<ApsTab filePath="/a.vvc" data={null} />);
    expect(
      screen.getByText("APS data not available for this codec."),
    ).toBeInTheDocument();
  });

  it("an empty APS list renders no section", () => {
    const { container } = render(
      <ApsTab filePath="/a.vvc" data={{ aps_list: [] }} />,
    );
    expect(container.querySelector(".aps-tab")).not.toBeNull();
    expect(container.querySelectorAll(".aps-section")).toHaveLength(0);
  });

  it("groups by type, counts 1 entry / N entries, marks active and inactive", () => {
    const { container } = render(
      <ApsTab
        filePath="/a.vvc"
        data={{
          aps_list: [
            { aps_id: 0, aps_type: "ALF", enabled: true, summary: "a" },
            { aps_id: 1, aps_type: "ALF", enabled: false, summary: "b" },
            { aps_id: 2, aps_type: "LMCS", enabled: true, summary: "c" },
            { aps_id: 3, aps_type: "FUTURE", enabled: true, summary: "d" },
          ],
        }}
      />,
    );
    expect(container.querySelectorAll(".aps-section")).toHaveLength(3);
    expect(screen.getByText("2 APS entries")).toBeInTheDocument();
    expect(screen.getAllByText("1 APS entry")).toHaveLength(2);
    expect(screen.getAllByText("Active")).toHaveLength(3);
    expect(screen.getAllByText("Inactive")).toHaveLength(1);
    // an unknown type still gets a (fallback-coloured) badge
    expect(screen.getByText("FUTURE")).toBeInTheDocument();
  });
});

describe("ProbsTab", () => {
  it("null data is the unavailable state; no file wins over data", () => {
    const { rerender } = render(<ProbsTab filePath="/a.ivf" data={null} />);
    expect(
      screen.getByText("Probability data not available for this codec."),
    ).toBeInTheDocument();
    rerender(
      <ProbsTab data={{ frame_index: 0, is_key_frame: true, entries: [] }} />,
    );
    expect(screen.getByText("No file loaded")).toBeInTheDocument();
  });

  it("an empty entry list shows the frame header and no groups", () => {
    const { container } = render(
      <ProbsTab
        filePath="/a.ivf"
        data={{ frame_index: 0, is_key_frame: true, entries: [] }}
      />,
    );
    expect(screen.getByText("Key Frame")).toBeInTheDocument();
    expect(screen.getByText(/Frame #0/)).toBeInTheDocument();
    expect(container.querySelectorAll(".probs-group")).toHaveLength(0);
  });

  it("groups entries, labels an inter frame, bar width is p/255", () => {
    const { container } = render(
      <ProbsTab
        filePath="/a.ivf"
        data={{
          frame_index: 12,
          is_key_frame: false,
          entries: [
            { group: "coef", label: "c0", probs: [0, 255] },
            { group: "mv", label: "joints", probs: [128] },
            { group: "coef", label: "c1", probs: [] },
          ],
        }}
      />,
    );
    expect(screen.getByText("Inter Frame")).toBeInTheDocument();
    const groups = container.querySelectorAll(".probs-group");
    expect(groups).toHaveLength(2);
    expect(groups[0].querySelectorAll(".probs-entry")).toHaveLength(2);
    const fills = Array.from(
      container.querySelectorAll<HTMLElement>(".prob-bar-fill"),
    ).map((e) => e.style.width);
    expect(fills[0]).toBe("0%");
    expect(fills[1]).toBe("100%");
    expect(parseFloat(fills[2])).toBeCloseTo((128 / 255) * 100, 3);
    expect(screen.getByTitle("255 / 255")).toBeInTheDocument();
  });
});

const flat4 = {
  name: "4x4 Intra Y",
  size: 4,
  pred_type: "Intra",
  plane: "Y",
  values: Array(16).fill(16),
};
const steep8 = {
  name: "8x8 Inter Y",
  size: 8,
  pred_type: "Inter",
  plane: "Y",
  values: Array.from({ length: 64 }, (_, i) => 16 + i),
};
const big32 = {
  name: "32x32 Intra Y",
  size: 32,
  pred_type: "Intra",
  plane: "Y",
  values: Array.from({ length: 1024 }, (_, i) => (i % 2 ? 115 : 200)),
};

describe("QmTab", () => {
  it("null data is the unavailable state", () => {
    render(<QmTab filePath="/a.hevc" data={null} />);
    expect(
      screen.getByText("QM data not available for this codec/frame."),
    ).toBeInTheDocument();
  });

  it("no matrices: header and legend, nothing else", () => {
    const { container } = render(
      <QmTab
        filePath="/a.hevc"
        data={{ scaling_list_enabled: false, matrices: [] }}
      />,
    );
    expect(screen.getByText("Disabled (flat)")).toBeInTheDocument();
    expect(container.querySelectorAll(".qm-matrix-block")).toHaveLength(0);
    expect(container.querySelector(".qm-legend-bar")!.children).toHaveLength(
      20,
    );
  });

  it("an all-16 matrix reads Flat (16); others draw one cell per value", () => {
    const { container } = render(
      <QmTab
        filePath="/a.hevc"
        data={{ scaling_list_enabled: true, matrices: [flat4, steep8] }}
      />,
    );
    expect(screen.getByText("Enabled")).toBeInTheDocument();
    expect(screen.getByText("Flat (16)")).toBeInTheDocument();
    const grid = container.querySelector<HTMLElement>(".qm-matrix-grid")!;
    expect(grid.children).toHaveLength(64);
    expect(grid.style.gridTemplateColumns).toBe("repeat(8, auto)");
    // 8x8 cells print their value
    expect(grid.children[63].textContent).toBe("79");
  });

  it("32x32 cells are drawn without text", () => {
    const { container } = render(
      <QmTab
        filePath="/a.hevc"
        data={{ scaling_list_enabled: true, matrices: [big32] }}
      />,
    );
    const cells = container.querySelector(".qm-matrix-grid")!.children;
    expect(cells).toHaveLength(1024);
    expect(cells[0].textContent).toBe("");
    expect(cells[0]).toHaveAttribute("title", "200");
  });

  it("Intra / Inter / All filter the matrices", () => {
    const { container } = render(
      <QmTab
        filePath="/a.hevc"
        data={{ scaling_list_enabled: true, matrices: [flat4, steep8, big32] }}
      />,
    );
    const names = () =>
      Array.from(container.querySelectorAll(".qm-matrix-name")).map(
        (e) => e.textContent,
      );
    expect(names()).toHaveLength(3);
    fireEvent.click(screen.getByRole("button", { name: "Intra" }));
    expect(names()).toEqual(["4x4 Intra Y", "32x32 Intra Y"]);
    fireEvent.click(screen.getByRole("button", { name: "Inter" }));
    expect(names()).toEqual(["8x8 Inter Y"]);
    expect(screen.getByRole("button", { name: "Inter" })).toHaveClass("active");
    fireEvent.click(screen.getByRole("button", { name: "All" }));
    expect(names()).toHaveLength(3);
  });
});
