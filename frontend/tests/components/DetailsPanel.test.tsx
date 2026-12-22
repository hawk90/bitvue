/**
 * DetailsPanel Component Tests
 * Tests details panel with frame-specific information
 */

import { describe, it, expect } from "vitest";
import { render, screen } from "@/test/test-utils";
import { DetailsPanel, type FrameDetails } from "../DetailsPanel";

describe("DetailsPanel", () => {
  const mockFrame: FrameDetails = {
    temporal_id: 0,
    display_order: 1,
    coding_order: 0,
    ref_frames: [0, 1],
  };

  it("should render details panel", () => {
    render(<DetailsPanel frame={mockFrame} />);

    expect(screen.getByText("Temporal Layer:")).toBeInTheDocument();
    expect(screen.getByText("Display Order:")).toBeInTheDocument();
  });

  it("should display temporal_id", () => {
    render(<DetailsPanel frame={mockFrame} />);

    const values = screen.getAllByText("0");
    expect(values).toContainEqual(expect.any(HTMLElement));
  });

  it("should display display_order", () => {
    render(<DetailsPanel frame={mockFrame} />);

    const values = screen.getAllByText("1");
    expect(values).toContainEqual(expect.any(HTMLElement));
  });

  it("should display coding_order", () => {
    render(<DetailsPanel frame={mockFrame} />);

    const values = screen.getAllByText("0");
    expect(values).toContainEqual(expect.any(HTMLElement));
  });

  it("should display ref_frames", () => {
    render(<DetailsPanel frame={mockFrame} />);

    expect(screen.getByText("0, 1")).toBeInTheDocument();
  });

  // No guessed layer: a frame without a temporal_id (H.264) shows "—", not "A".
  it('should display "—" for missing temporal_id, never a guessed layer', () => {
    const frameWithoutTemporalId: FrameDetails = {
      display_order: 1,
      coding_order: 0,
      ref_frames: [0],
    };

    render(<DetailsPanel frame={frameWithoutTemporalId} />);

    expect(screen.getByText("—")).toBeInTheDocument();
    expect(screen.queryByText("A")).toBeNull();
  });

  it('should display "N/A" for missing display_order', () => {
    const frameWithoutDisplayOrder: FrameDetails = {
      temporal_id: 0,
      coding_order: 0,
    };

    render(<DetailsPanel frame={frameWithoutDisplayOrder} />);

    const naValues = screen.queryAllByText("N/A");
    expect(naValues.length).toBeGreaterThan(0);
  });

  it('should display "N/A" for missing coding_order', () => {
    const frameWithoutCodingOrder: FrameDetails = {
      temporal_id: 0,
      display_order: 1,
    };

    render(<DetailsPanel frame={frameWithoutCodingOrder} />);

    const naValues = screen.queryAllByText("N/A");
    expect(naValues.length).toBeGreaterThan(0);
  });

  it('should display "None" for empty ref_frames', () => {
    const frameWithoutRefs: FrameDetails = {
      temporal_id: 0,
      ref_frames: [],
    };

    render(<DetailsPanel frame={frameWithoutRefs} />);

    expect(screen.getByText("None")).toBeInTheDocument();
  });

  // Unknown references (H.264 inter frames: reference lists are not built) are not "None".
  it('should display "not available" for undefined ref_frames, not "None"', () => {
    const frameWithoutRefs: FrameDetails = {
      temporal_id: 0,
    };

    render(<DetailsPanel frame={frameWithoutRefs} />);

    expect(screen.getByText("not available")).toBeInTheDocument();
    expect(screen.queryByText("None")).toBeNull();
  });

  it("should handle null frame", () => {
    render(<DetailsPanel frame={null} />);

    expect(screen.getAllByText("—")).toHaveLength(2); // temporal layer, references
    expect(screen.queryByText("A")).toBeNull();
    const naValues = screen.queryAllByText("N/A");
    expect(naValues.length).toBeGreaterThan(0);
  });

  it("should use React.memo for performance", () => {
    const { rerender } = render(<DetailsPanel frame={mockFrame} />);

    rerender(<DetailsPanel frame={mockFrame} />);

    expect(screen.getByText("Temporal Layer:")).toBeInTheDocument();
  });

  it("should handle single reference frame", () => {
    const frameWithSingleRef: FrameDetails = {
      temporal_id: 0,
      ref_frames: [5],
    };

    render(<DetailsPanel frame={frameWithSingleRef} />);

    const values = screen.getAllByText("5");
    expect(values).toContainEqual(expect.any(HTMLElement));
  });

  it("should handle multiple reference frames", () => {
    const frameWithMultipleRefs: FrameDetails = {
      temporal_id: 0,
      ref_frames: [0, 1, 2, 3],
    };

    render(<DetailsPanel frame={frameWithMultipleRefs} />);

    expect(screen.getByText("0, 1, 2, 3")).toBeInTheDocument();
  });
});

describe("DetailsPanel edge cases", () => {
  it("should handle frame with only temporal_id", () => {
    const minimalFrame: FrameDetails = {
      temporal_id: 2,
    };

    render(<DetailsPanel frame={minimalFrame} />);

    const values = screen.getAllByText("2");
    expect(values).toContainEqual(expect.any(HTMLElement));
    expect(screen.getAllByText("N/A").length).toBeGreaterThan(0);
    expect(screen.getByText("not available")).toBeInTheDocument();
  });

  it("should handle high temporal_id values", () => {
    const highTemporalFrame: FrameDetails = {
      temporal_id: 7,
    };

    render(<DetailsPanel frame={highTemporalFrame} />);

    const values = screen.getAllByText("7");
    expect(values).toContainEqual(expect.any(HTMLElement));
  });

  it("should handle large reference frame arrays", () => {
    const frameWithManyRefs: FrameDetails = {
      temporal_id: 0,
      ref_frames: [0, 1, 2, 3, 4, 5, 6, 7, 8, 9],
    };

    render(<DetailsPanel frame={frameWithManyRefs} />);

    expect(
      screen.getByText("0, 1, 2, 3, 4, 5, 6, 7, 8, 9"),
    ).toBeInTheDocument();
  });
});

describe("DetailsPanel references (#716)", () => {
  it("are one list value that can move under its label", () => {
    const { container } = render(
      <DetailsPanel
        frame={{
          temporal_id: 0,
          display_order: 3,
          coding_order: 3,
          ref_frames: [1, 1, 0, 0, 1, 0, 1],
        }}
      />,
    );
    const refs = container.querySelectorAll(".details-refs");
    expect(refs).toHaveLength(1);
    expect(refs[0].textContent).toBe("1, 1, 0, 0, 1, 0, 1");
    expect(container.firstElementChild).toHaveClass("details-panel");
  });
});

// "None" only when a frame is known to reference nothing: an empty list, or an intra-coded
// frame type; an inter frame whose references are unknown (H.264) is "not available".
describe("DetailsPanel references", () => {
  it.each([
    ["IDR", undefined, "None"],
    ["I", undefined, "None"],
    ["KEY", undefined, "None"],
    ["P", undefined, "not available"],
    ["B", undefined, "not available"],
    [undefined, undefined, "not available"],
    ["P", [], "None"],
    ["B", [3, 7], "3, 7"],
  ])("%s with ref_frames %j shows %s", (frame_type, ref_frames, text) => {
    render(
      <DetailsPanel
        frame={{ frame_type, ref_frames, display_order: 0, coding_order: 0 }}
      />,
    );
    expect(screen.getByText(text)).toBeInTheDocument();
  });
});

// H.265: the picture's NAL unit type is shown when the indexer gives one, never made up.
describe("DetailsPanel picture type", () => {
  it("shows the NAL unit type of an H.265 picture", () => {
    render(
      <DetailsPanel
        frame={{ frame_type: "B", picture_type: "RASL_N", display_order: 1 }}
      />,
    );
    expect(screen.getByText("Picture Type:")).toBeInTheDocument();
    expect(screen.getByText("RASL_N")).toBeInTheDocument();
  });

  it("a long VP9 picture type wraps instead of being cut off, and its full text is the title", () => {
    render(
      <DetailsPanel
        frame={{
          frame_type: "P",
          picture_type: "INTER_FRAME, hidden",
        }}
      />,
    );
    const value = screen.getByText("INTER_FRAME, hidden");
    expect(value).toHaveClass("details-wrap");
    expect(value).toHaveAttribute("title", "INTER_FRAME, hidden");
  });

  it("has no picture type row for other codecs", () => {
    render(<DetailsPanel frame={{ frame_type: "P", display_order: 1 }} />);
    expect(screen.queryByText("Picture Type:")).toBeNull();
  });
});
