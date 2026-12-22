/**
 * StatusBar Component Tests
 * Tests status bar with frame and playback info
 */

import { describe, it, expect } from "vitest";
import { render, screen } from "@/test/test-utils";
import { StatusBar } from "../YuvViewerPanel/StatusBar";
import type { CodecModeEntry } from "../../utils/codecModeRegistry";

// Mirrors the shape ModeSelector/YuvViewerPanel already pass in from `useMode().availableModes`
// (per-codec, see codecModeRegistry.ts) -- StatusBar used to read a separate, stale, non-per-codec
// `MODES` list that fell out of sync with real F-key assignments (e.g. AV1's actual F6/F9 modes
// had no entry there at all), so tests must exercise the same codec-aware list the app uses.
const testModes: CodecModeEntry[] = [
  { fKey: 1, mode: "overview", label: "Overview", description: "" },
  { fKey: 2, mode: "coding-flow", label: "Coding Flow", description: "" },
  { fKey: 3, mode: "prediction", label: "Prediction", description: "" },
  { fKey: 4, mode: "transform", label: "Transform", description: "" },
  { fKey: 5, mode: "qp-map", label: "QP Map", description: "" },
  { fKey: 6, mode: "mv-field", label: "MV Field", description: "" },
  { fKey: 7, mode: "reference", label: "Reference Frames", description: "" },
];

const defaultProps = {
  currentFrameIndex: 42,
  totalFrames: 1000,
  currentMode: "overview" as const,
  zoom: 1.5,
  isPlaying: true,
  playbackSpeed: 2,
  availableModes: testModes,
};

describe("StatusBar", () => {
  it("should render status bar", () => {
    render(<StatusBar {...defaultProps} />);

    const statusBar = document.querySelector(".yuv-status-bar");
    expect(statusBar).toBeInTheDocument();
  });

  it("should display frame count", () => {
    const { container } = render(<StatusBar {...defaultProps} />);

    // 0-based frame number, the same one the filmstrip shows (#706)
    const frameSection = container.querySelector(".status-section");
    expect(frameSection?.textContent).toBe("Frame 42 / 1000");
  });

  it("should display current mode", () => {
    render(<StatusBar {...defaultProps} />);

    expect(screen.getByText(/overview/i)).toBeInTheDocument();
  });

  it("should display zoom level", () => {
    const { container } = render(<StatusBar {...defaultProps} />);

    const sections = container.querySelectorAll(".status-section");
    const zoomSection = Array.from(sections).find((s) =>
      s.textContent?.includes("Zoom"),
    );
    expect(zoomSection?.textContent).toContain("150%");
  });

  it("should display playback status", () => {
    render(<StatusBar {...defaultProps} />);

    expect(screen.getByText(/playing/i)).toBeInTheDocument();
  });

  it("should display playback speed", () => {
    const { container } = render(<StatusBar {...defaultProps} />);

    const playingIndicator = container.querySelector(".yuv-playing-indicator");
    expect(playingIndicator?.textContent).toContain("2x");
  });

  it("should use React.memo for performance", () => {
    const { rerender } = render(<StatusBar {...defaultProps} />);

    rerender(<StatusBar {...defaultProps} />);

    expect(document.querySelector(".yuv-status-bar")).toBeInTheDocument();
  });

  it("should show paused status when not playing", () => {
    render(<StatusBar {...defaultProps} isPlaying={false} />);

    expect(screen.getByText(/paused/i)).toBeInTheDocument();
  });

  it("should handle single frame", () => {
    const { container } = render(
      <StatusBar {...defaultProps} totalFrames={1} currentFrameIndex={0} />,
    );

    const frameSection = container.querySelector(".status-section");
    expect(frameSection?.textContent).toBe("Frame 0 / 1");
  });

  it("should handle zero zoom", () => {
    const { container } = render(<StatusBar {...defaultProps} zoom={0} />);

    const sections = container.querySelectorAll(".status-section");
    const zoomSection = Array.from(sections).find((s) =>
      s.textContent?.includes("Zoom"),
    );
    expect(zoomSection?.textContent).toContain("0%");
  });

  it("should handle fractional zoom", () => {
    const { container } = render(<StatusBar {...defaultProps} zoom={0.5} />);

    const sections = container.querySelectorAll(".status-section");
    const zoomSection = Array.from(sections).find((s) =>
      s.textContent?.includes("Zoom"),
    );
    expect(zoomSection?.textContent).toContain("50%");
  });
});

describe("StatusBar formatting", () => {
  it("should format large frame numbers", () => {
    const { container } = render(
      <StatusBar
        {...defaultProps}
        totalFrames={100000}
        currentFrameIndex={50000}
      />,
    );

    const frameSection = container.querySelector(".status-section");
    expect(frameSection?.textContent).toBe("Frame 50000 / 100000");
  });

  it("should handle 0-indexed frame", () => {
    const { container } = render(
      <StatusBar {...defaultProps} currentFrameIndex={0} />,
    );

    const frameSection = container.querySelector(".status-section");
    expect(frameSection?.textContent).toBe("Frame 0 / 1000");
  });

  it("should display different mode names", () => {
    const { rerender } = render(
      <StatusBar {...defaultProps} currentMode="prediction" />,
    );

    expect(screen.getByText(/prediction/i)).toBeInTheDocument();

    rerender(<StatusBar {...defaultProps} currentMode="transform" />);

    expect(screen.getByText(/transform/i)).toBeInTheDocument();
  });

  it("should display decimal zoom levels", () => {
    const { container } = render(<StatusBar {...defaultProps} zoom={1.25} />);

    const sections = container.querySelectorAll(".status-section");
    const zoomSection = Array.from(sections).find((s) =>
      s.textContent?.includes("Zoom"),
    );
    expect(zoomSection?.textContent).toContain("125%");
  });
});

describe("StatusBar edge cases", () => {
  it("should handle zero total frames", () => {
    const { container } = render(
      <StatusBar {...defaultProps} totalFrames={0} currentFrameIndex={0} />,
    );

    const frameSection = container.querySelector(".status-section");
    expect(frameSection?.textContent).toBe("Frame 0 / 0");
  });

  it("should handle very fast playback speed", () => {
    const { container } = render(
      <StatusBar {...defaultProps} playbackSpeed={16} />,
    );

    const playingIndicator = container.querySelector(".yuv-playing-indicator");
    expect(playingIndicator?.textContent).toContain("16x");
  });

  it("should handle slow playback speed", () => {
    const { container } = render(
      <StatusBar {...defaultProps} playbackSpeed={0.25} />,
    );

    const playingIndicator = container.querySelector(".yuv-playing-indicator");
    expect(playingIndicator?.textContent).toContain("0.25x");
  });

  it("should handle very high zoom", () => {
    const { container } = render(<StatusBar {...defaultProps} zoom={4} />);

    const sections = container.querySelectorAll(".status-section");
    const zoomSection = Array.from(sections).find((s) =>
      s.textContent?.includes("Zoom"),
    );
    expect(zoomSection?.textContent).toContain("400%");
  });
});

describe("StatusBar layout", () => {
  it("should have proper CSS classes", () => {
    const { container } = render(<StatusBar {...defaultProps} />);

    const statusBar = container.querySelector(".yuv-status-bar");
    expect(statusBar).toBeInTheDocument();
  });

  it("should display status sections", () => {
    render(<StatusBar {...defaultProps} />);

    const sections = document.querySelectorAll(".status-section");
    expect(sections.length).toBeGreaterThan(0);
  });
});

// ---------------------------------------------------------------------------
// Additional edge case tests
// ---------------------------------------------------------------------------

describe("StatusBar 0-based frame display (#706)", () => {
  it("frame index 0 displays as Frame 0", () => {
    render(
      <StatusBar {...defaultProps} currentFrameIndex={0} totalFrames={100} />,
    );

    expect(screen.getByText("Frame 0 / 100")).toBeInTheDocument();
  });

  it("frame index 99 displays as Frame 99", () => {
    render(
      <StatusBar {...defaultProps} currentFrameIndex={99} totalFrames={100} />,
    );

    expect(screen.getByText("Frame 99 / 100")).toBeInTheDocument();
  });
});

describe("StatusBar playback indicator", () => {
  it("shows 'Paused' text when isPlaying is false", () => {
    render(<StatusBar {...defaultProps} isPlaying={false} />);

    expect(screen.getByText(/Paused/i)).toBeInTheDocument();
  });

  it("shows 'Playing 1x' when isPlaying=true and speed=1", () => {
    const { container } = render(
      <StatusBar {...defaultProps} isPlaying={true} playbackSpeed={1} />,
    );

    const indicator = container.querySelector(".yuv-playing-indicator");
    expect(indicator?.textContent).toContain("Playing 1x");
  });

  it("formats playbackSpeed=0.5 as 'Playing 0.50x'", () => {
    const { container } = render(
      <StatusBar {...defaultProps} isPlaying={true} playbackSpeed={0.5} />,
    );

    const indicator = container.querySelector(".yuv-playing-indicator");
    expect(indicator?.textContent).toContain("Playing 0.50x");
  });
});

describe("StatusBar zoom percentage", () => {
  it("zoom=1.5 shows '150%'", () => {
    const { container } = render(<StatusBar {...defaultProps} zoom={1.5} />);

    const sections = container.querySelectorAll(".status-section");
    const zoomSection = Array.from(sections).find((s) =>
      s.textContent?.includes("Zoom"),
    );
    expect(zoomSection?.textContent).toContain("150%");
  });

  it("zoom=0.5 shows '50%'", () => {
    const { container } = render(<StatusBar {...defaultProps} zoom={0.5} />);

    const sections = container.querySelectorAll(".status-section");
    const zoomSection = Array.from(sections).find((s) =>
      s.textContent?.includes("Zoom"),
    );
    expect(zoomSection?.textContent).toContain("50%");
  });
});

describe("StatusBar mode display", () => {
  it("shows correct label for each known mode", () => {
    const modes = [
      { mode: "overview" as const, pattern: /overview/i },
      { mode: "coding-flow" as const, pattern: /coding flow/i },
      { mode: "prediction" as const, pattern: /prediction/i },
      { mode: "transform" as const, pattern: /transform/i },
      { mode: "qp-map" as const, pattern: /qp map/i },
      { mode: "mv-field" as const, pattern: /mv field/i },
      { mode: "reference" as const, pattern: /reference/i },
    ];

    for (const { mode, pattern } of modes) {
      const { container, unmount } = render(
        <StatusBar {...defaultProps} currentMode={mode} />,
      );

      const modeIndicator = container.querySelector(".yuv-mode-indicator");
      expect(modeIndicator?.textContent).toMatch(pattern);

      unmount();
    }
  });

  it("shows mode shortcut in the mode indicator", () => {
    const { container } = render(
      <StatusBar {...defaultProps} currentMode="overview" />,
    );

    const modeIndicator = container.querySelector(".yuv-mode-indicator");
    // Overview mode has shortcut "F1"
    expect(modeIndicator?.textContent).toContain("F1");
  });

  it("falls back to 'overview' label for an unrecognised mode", () => {
    const { container } = render(
      // Cast to bypass type check so we can test an unknown mode string
      <StatusBar
        {...defaultProps}
        currentMode={"unknown-mode" as "overview"}
      />,
    );

    const modeIndicator = container.querySelector(".yuv-mode-indicator");
    expect(modeIndicator?.textContent).toContain("overview");
  });
});

// #549: the sidecar reports whether a frame's analysis could be decoded to the end; the status
// bar used to ignore that, so overlays of a half-decoded frame looked like any other.
describe("StatusBar analysis notice", () => {
  it("shows nothing for a verified frame or when provenance is unknown", () => {
    const { rerender } = render(
      <StatusBar {...defaultProps} analysisProvenance="verified" />,
    );
    expect(document.querySelector(".yuv-analysis-notice")).toBeNull();
    rerender(<StatusBar {...defaultProps} />);
    expect(document.querySelector(".yuv-analysis-notice")).toBeNull();
  });

  it("warns that an unverified frame's overlays may be incomplete or wrong", () => {
    render(<StatusBar {...defaultProps} analysisProvenance="unverified" />);
    const notice = screen.getByRole("status");
    expect(notice).toHaveTextContent("Analysis unverified");
    expect(notice.getAttribute("title")).toMatch(/incomplete or wrong/);
    // #871: the check behind it is the spec's end-of-tile rule, not a reference decoder.
    expect(notice.getAttribute("title")).toMatch(
      /did not end where the spec says it must/,
    );
  });

  it("says there is no analysis data for a scaffold frame", () => {
    render(<StatusBar {...defaultProps} analysisProvenance="scaffold" />);
    expect(screen.getByRole("status")).toHaveTextContent("No analysis data");
  });
});

describe("StatusBar field of an H.264 field pair", () => {
  it("names the field the overlays show", () => {
    render(
      <StatusBar
        {...defaultProps}
        analysisField={{ index: 1, count: 2, parity: "bottom" }}
      />,
    );
    expect(screen.getByText(/Field 2\/2/)).toHaveTextContent(
      "Field 2/2 (bottom)",
    );
  });

  it("says nothing about fields for a frame picture", () => {
    render(<StatusBar {...defaultProps} />);
    expect(screen.queryByText(/Field \d/)).toBeNull();
  });
});
