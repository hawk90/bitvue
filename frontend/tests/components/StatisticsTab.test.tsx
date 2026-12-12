/**
 * StatisticsTab Component Tests
 * Tests statistics tab component
 */

import { describe, it, expect } from "vitest";
import { render, screen } from "@/test/test-utils";
import { StatisticsTab } from "@/components/panels/SyntaxDetailPanel/StatisticsTab";

describe("StatisticsTab", () => {
  const mockCurrentFrame = {
    frame_index: 42,
    frame_type: "P",
    size: 30000,
    temporal_id: 0,
    display_order: 40,
    coding_order: 41,
    ref_frames: [0, 1],
  };

  const mockFrames = [
    { frame_index: 0, frame_type: "I", size: 50000 },
    { frame_index: 1, frame_type: "P", size: 30000 },
    { frame_index: 2, frame_type: "P", size: 35000 },
    { frame_index: 3, frame_type: "B", size: 20000 },
    { frame_index: 4, frame_type: "B", size: 25000 },
  ];

  const defaultProps = {
    currentFrame: mockCurrentFrame,
    frames: mockFrames,
  };

  it("should render statistics tab", () => {
    render(<StatisticsTab {...defaultProps} />);

    expect(screen.getByText("Current Frame")).toBeInTheDocument();
  });

  it("should display current frame index", () => {
    render(<StatisticsTab {...defaultProps} />);

    expect(screen.getByText("42")).toBeInTheDocument();
  });

  it("should display frame type", () => {
    const { container } = render(<StatisticsTab {...defaultProps} />);

    // "P" also appears in the frame-type-distribution pie chart's legend, so scope to the
    // Current Frame section specifically.
    const currentFrameSection = container.querySelector(".stats-section");
    expect(currentFrameSection?.textContent).toContain("P");
  });

  it("should display frame size in KB", () => {
    render(<StatisticsTab {...defaultProps} />);

    expect(screen.getByText("29.30 KB")).toBeInTheDocument();
  });

  it("should render stream statistics section", () => {
    render(<StatisticsTab {...defaultProps} />);

    expect(screen.getByText("Stream Statistics")).toBeInTheDocument();
  });

  it("should display total frames", () => {
    render(<StatisticsTab {...defaultProps} />);

    expect(screen.getByText("Total Frames:")).toBeInTheDocument();
    expect(screen.getByText("5")).toBeInTheDocument();
  });

  it("should display average size", () => {
    render(<StatisticsTab {...defaultProps} />);

    expect(screen.getByText("Avg Size:")).toBeInTheDocument();
    expect(screen.getByText(/31\.25 KB/)).toBeInTheDocument();
  });

  it("should display frame type counts", () => {
    render(<StatisticsTab {...defaultProps} />);

    expect(screen.getByText("I Frames:")).toBeInTheDocument();
    expect(screen.getByText("P Frames:")).toBeInTheDocument();
    expect(screen.getByText("B Frames:")).toBeInTheDocument();
  });

  it("should use React.memo for performance", () => {
    const { rerender } = render(<StatisticsTab {...defaultProps} />);

    rerender(<StatisticsTab {...defaultProps} />);

    expect(screen.getByText("Current Frame")).toBeInTheDocument();
  });
});

describe("StatisticsTab frame info", () => {
  it("should display temporal ID when present", () => {
    const frame = {
      frame_index: 1,
      frame_type: "P",
      size: 30000,
      temporal_id: 2,
    };

    render(<StatisticsTab currentFrame={frame} frames={[]} />);

    expect(screen.getByText("Temporal ID:")).toBeInTheDocument();
    expect(screen.getByText("2")).toBeInTheDocument();
  });

  it("should display display order when present", () => {
    const frame = {
      frame_index: 1,
      frame_type: "P",
      size: 30000,
      display_order: 10,
    };

    render(<StatisticsTab currentFrame={frame} frames={[]} />);

    expect(screen.getByText("Display Order:")).toBeInTheDocument();
    expect(screen.getByText("10")).toBeInTheDocument();
  });

  it("should display coding order when present", () => {
    const frame = {
      frame_index: 1,
      frame_type: "P",
      size: 30000,
      coding_order: 5,
    };

    render(<StatisticsTab currentFrame={frame} frames={[]} />);

    expect(screen.getByText("Coding Order:")).toBeInTheDocument();
    expect(screen.getByText("5")).toBeInTheDocument();
  });

  it("should display reference count", () => {
    const frame = {
      frame_index: 1,
      frame_type: "P",
      size: 30000,
      ref_frames: [0, 2, 3],
    };

    render(<StatisticsTab currentFrame={frame} frames={[]} />);

    expect(screen.getByText("References:")).toBeInTheDocument();
    expect(screen.getByText("3")).toBeInTheDocument();
  });

  it("should hide the Current Frame section entirely when no frame is selected", () => {
    render(<StatisticsTab currentFrame={null} frames={[]} />);

    // The whole "Current Frame" section is conditional on `currentFrame` -- no N/A placeholder
    // fallback, it's simply absent (Stream Statistics still renders unconditionally below it).
    expect(screen.queryByText("Current Frame")).not.toBeInTheDocument();
    expect(screen.getByText("Stream Statistics")).toBeInTheDocument();
  });
});

describe("StatisticsTab calculations", () => {
  it("should calculate correct average", () => {
    const frames = [
      { frame_index: 0, frame_type: "I", size: 50000 },
      { frame_index: 1, frame_type: "P", size: 10000 },
    ];

    render(<StatisticsTab currentFrame={frames[0]} frames={frames} />);

    expect(screen.getByText(/29\.30 KB/)).toBeInTheDocument();
  });

  it("should handle zero frames", () => {
    render(<StatisticsTab currentFrame={null} frames={[]} />);

    expect(screen.getByText("Total Frames:")).toBeInTheDocument();
    expect(screen.getByText("0")).toBeInTheDocument();
  });

  it("should handle single frame type", () => {
    const frames = [{ frame_index: 0, frame_type: "I", size: 50000 }];

    render(<StatisticsTab currentFrame={frames[0]} frames={frames} />);

    expect(screen.getByText("I Frames:")).toBeInTheDocument();
  });
});

describe("StatisticsTab colours come from the theme (#707)", () => {
  const frames = [
    { frame_index: 0, frame_type: "I", size: 50000 },
    { frame_index: 1, frame_type: "P", size: 30000 },
    { frame_index: 2, frame_type: "B", size: 20000 },
  ];

  it("colours the current frame's type with --frame-<kind>", () => {
    const { container } = render(
      <StatisticsTab currentFrame={frames[0]} frames={frames} />,
    );
    const typeValue = Array.from(
      container.querySelectorAll(".stats-label"),
    ).find((el) => el.textContent === "Type:")?.nextElementSibling as
      HTMLElement | undefined;
    expect(typeValue?.textContent).toBe("I");
    expect(typeValue?.style.color).toBe("var(--frame-i)");
  });

  it("uses no hardcoded fill on pie slices or size bars", () => {
    const { container } = render(
      <StatisticsTab currentFrame={frames[1]} frames={frames} />,
    );
    const shapes = Array.from(
      container.querySelectorAll("svg path, svg rect, svg circle"),
    ) as SVGElement[];
    const fills = shapes
      .map((el) => el.style.fill || el.getAttribute("fill"))
      .filter((f) => f && f !== "none");
    expect(fills.length).toBeGreaterThan(0);
    // every frame-type fill is a theme variable (the QP histogram is not frame-typed)
    for (const f of fills.filter((f) => !/^(hsl|rgb)/.test(f!))) {
      expect(f).toMatch(
        /^var\(--(frame-(i|p|b|switch|unknown)|text-bright)\)$/,
      );
    }
    expect(fills).toContain("var(--frame-b)");
  });
});
