/**
 * Frame Sizes Legend Component Tests
 */

import { describe, it, expect, vi } from "vitest";
import { act, renderAct, screen, fireEvent } from "@/test/test-utils";
import { FrameSizesLegend } from "@/components/FrameSizesLegend";
import { trackListeners } from "@/test/listenerTracker";

type SizeMetrics = {
  showBitrateBar: boolean;
  showBitrateCurve: boolean;
  showAvgSize: boolean;
  showMinSize: boolean;
  showMaxSize: boolean;
  showMovingAvg: boolean;
  showBlockMinQP: boolean;
  showBlockMaxQP: boolean;
};

const mockSizeMetrics: SizeMetrics = {
  showBitrateBar: true,
  showBitrateCurve: false,
  showAvgSize: true,
  showMinSize: false,
  showMaxSize: true,
  showMovingAvg: true,
  showBlockMinQP: false,
  showBlockMaxQP: false,
};

describe("FrameSizesLegend", () => {
  it("should render floating legend panel", async () => {
    await renderAct(
      <FrameSizesLegend
        sizeMetrics={mockSizeMetrics}
        onToggleMetric={vi.fn()}
      />,
    );

    const legend = document.querySelector(".frame-sizes-legend.floating");
    expect(legend).toBeInTheDocument();
  });

  it("should render drag handle", async () => {
    const { container } = await renderAct(
      <FrameSizesLegend
        sizeMetrics={mockSizeMetrics}
        onToggleMetric={vi.fn()}
      />,
    );

    expect(container.querySelector(".legend-drag-handle")).toBeInTheDocument();
  });

  it("should render drag gripper icon", async () => {
    const { container } = await renderAct(
      <FrameSizesLegend
        sizeMetrics={mockSizeMetrics}
        onToggleMetric={vi.fn()}
      />,
    );

    expect(container.querySelector(".codicon-gripper")).toBeInTheDocument();
  });

  it("should render all metric items", async () => {
    const { container } = await renderAct(
      <FrameSizesLegend
        sizeMetrics={mockSizeMetrics}
        onToggleMetric={vi.fn()}
      />,
    );

    const items = container.querySelectorAll(".legend-item");
    expect(items).toHaveLength(8);
  });

  it("should render metric labels", async () => {
    await renderAct(
      <FrameSizesLegend
        sizeMetrics={mockSizeMetrics}
        onToggleMetric={vi.fn()}
      />,
    );

    expect(screen.getByText("Bitrate Bar")).toBeInTheDocument();
    expect(screen.getByText("Bitrate Curve")).toBeInTheDocument();
    expect(screen.getByText("Avg Size")).toBeInTheDocument();
    expect(screen.getByText("Min Size")).toBeInTheDocument();
    expect(screen.getByText("Max Size")).toBeInTheDocument();
    expect(screen.getByText("Moving Avg")).toBeInTheDocument();
    expect(screen.getByText("Block Min QP")).toBeInTheDocument();
    expect(screen.getByText("Block Max QP")).toBeInTheDocument();
  });

  it("should render color indicators", async () => {
    const { container } = await renderAct(
      <FrameSizesLegend
        sizeMetrics={mockSizeMetrics}
        onToggleMetric={vi.fn()}
      />,
    );

    const indicators = container.querySelectorAll(".legend-color-indicator");
    expect(indicators).toHaveLength(8);
  });

  it("should apply active class to enabled metrics", async () => {
    const { container } = await renderAct(
      <FrameSizesLegend
        sizeMetrics={mockSizeMetrics}
        onToggleMetric={vi.fn()}
      />,
    );

    const activeItems = container.querySelectorAll(".legend-item.active");
    expect(activeItems).toHaveLength(4); // showBitrateBar, showAvgSize, showMaxSize, showMovingAvg
  });

  it("should not apply active class to disabled metrics", async () => {
    const { container } = await renderAct(
      <FrameSizesLegend
        sizeMetrics={mockSizeMetrics}
        onToggleMetric={vi.fn()}
      />,
    );

    const inactiveItems = container.querySelectorAll(
      ".legend-item:not(.active)",
    );
    expect(inactiveItems).toHaveLength(4);
  });

  it("should call onToggleMetric when item clicked", async () => {
    const onToggleMetric = vi.fn();
    const { container } = await renderAct(
      <FrameSizesLegend
        sizeMetrics={mockSizeMetrics}
        onToggleMetric={onToggleMetric}
      />,
    );

    const firstItem = container.querySelector(".legend-item");
    if (firstItem) {
      fireEvent.click(firstItem);
      expect(onToggleMetric).toHaveBeenCalledTimes(1);
    }
  });

  it("should start with default position", async () => {
    const { container } = await renderAct(
      <FrameSizesLegend
        sizeMetrics={mockSizeMetrics}
        onToggleMetric={vi.fn()}
      />,
    );

    const legend = container.querySelector(
      ".frame-sizes-legend",
    ) as HTMLElement;
    expect(legend.style.left).toContain("px");
    expect(legend.style.top).toContain("px");
  });

  it("should update position when dragging", async () => {
    const { container } = await renderAct(
      <FrameSizesLegend
        sizeMetrics={mockSizeMetrics}
        onToggleMetric={vi.fn()}
      />,
    );

    const handle = container.querySelector(".legend-drag-handle");
    if (handle) {
      fireEvent.mouseDown(handle, { clientX: 100, clientY: 100 });

      // Simulate mouse move
      const mouseMoveEvent = new MouseEvent("mousemove", {
        clientX: 150,
        clientY: 150,
      });
      act(() => {
        document.dispatchEvent(mouseMoveEvent);
      });

      fireEvent.mouseUp(handle);
    }

    // Position should be updated (actual value depends on window size)
    const legend = container.querySelector(
      ".frame-sizes-legend",
    ) as HTMLElement;
    expect(legend.style.left).toBeTruthy();
  });

  it("should clamp position within window bounds", async () => {
    // Mock window size
    const originalInnerWidth = window.innerWidth;
    const originalInnerHeight = window.innerHeight;

    Object.defineProperty(window, "innerWidth", {
      value: 800,
      configurable: true,
    });
    Object.defineProperty(window, "innerHeight", {
      value: 600,
      configurable: true,
    });

    const { container } = await renderAct(
      <FrameSizesLegend
        sizeMetrics={mockSizeMetrics}
        onToggleMetric={vi.fn()}
      />,
    );

    const handle = container.querySelector(".legend-drag-handle");
    if (handle) {
      fireEvent.mouseDown(handle, { clientX: 100, clientY: 100 });

      // Try to move beyond window bounds
      const mouseMoveEvent = new MouseEvent("mousemove", {
        clientX: -1000,
        clientY: -1000,
      });
      act(() => {
        document.dispatchEvent(mouseMoveEvent);
      });

      fireEvent.mouseUp(handle);
    }

    // Restore window size
    Object.defineProperty(window, "innerWidth", {
      value: originalInnerWidth,
      configurable: true,
    });
    Object.defineProperty(window, "innerHeight", {
      value: originalInnerHeight,
      configurable: true,
    });

    const legend = container.querySelector(
      ".frame-sizes-legend",
    ) as HTMLElement;
    const x = parseInt(legend.style.left);
    const y = parseInt(legend.style.top);

    expect(x).toBeGreaterThanOrEqual(0);
    expect(y).toBeGreaterThanOrEqual(0);
  });

  it("should set cursor to grabbing when dragging", async () => {
    const { container } = await renderAct(
      <FrameSizesLegend
        sizeMetrics={mockSizeMetrics}
        onToggleMetric={vi.fn()}
      />,
    );

    const handle = container.querySelector(".legend-drag-handle");
    if (handle) {
      fireEvent.mouseDown(handle);
      const legend = container.querySelector(
        ".frame-sizes-legend",
      ) as HTMLElement;
      expect(legend.style.cursor).toBe("grabbing");

      fireEvent.mouseUp(handle);
      expect(legend.style.cursor).not.toBe("grabbing");
    }
  });

  it("should have fixed positioning", async () => {
    const { container } = await renderAct(
      <FrameSizesLegend
        sizeMetrics={mockSizeMetrics}
        onToggleMetric={vi.fn()}
      />,
    );

    const legend = container.querySelector(
      ".frame-sizes-legend",
    ) as HTMLElement;
    expect(legend.style.position).toBe("fixed");
  });

  it("should have high z-index", async () => {
    const { container } = await renderAct(
      <FrameSizesLegend
        sizeMetrics={mockSizeMetrics}
        onToggleMetric={vi.fn()}
      />,
    );

    const legend = container.querySelector(
      ".frame-sizes-legend",
    ) as HTMLElement;
    expect(legend.style.zIndex).toBe("1000");
  });

  it("should render all 8 metrics with correct colors", async () => {
    const { container } = await renderAct(
      <FrameSizesLegend
        sizeMetrics={mockSizeMetrics}
        onToggleMetric={vi.fn()}
      />,
    );

    const indicators = container.querySelectorAll(".legend-color-indicator");
    const expectedColors = [
      "rgba(0, 200, 200, 0.9)", // Bitrate Bar
      "rgb(0, 220, 220)", // Bitrate Curve (browser omits alpha when 1)
      "rgba(255, 255, 0, 0.7)", // Avg Size
      "rgba(100, 150, 255, 0.7)", // Min Size
      "rgba(255, 0, 0, 0.7)", // Max Size
      "rgba(0, 150, 255, 0.7)", // Moving Avg
      "rgba(180, 100, 255, 0.9)", // Block Min QP
      "rgba(255, 100, 0, 0.9)", // Block Max QP
    ];

    indicators.forEach((indicator, i) => {
      expect((indicator as HTMLElement).style.backgroundColor).toBe(
        expectedColors[i],
      );
    });
  });

  it("should render legend content wrapper", async () => {
    const { container } = await renderAct(
      <FrameSizesLegend
        sizeMetrics={mockSizeMetrics}
        onToggleMetric={vi.fn()}
      />,
    );

    expect(container.querySelector(".legend-content")).toBeInTheDocument();
  });

  it("should handle all metrics disabled", async () => {
    const allDisabled: SizeMetrics = {
      showBitrateBar: false,
      showBitrateCurve: false,
      showAvgSize: false,
      showMinSize: false,
      showMaxSize: false,
      showMovingAvg: false,
      showBlockMinQP: false,
      showBlockMaxQP: false,
    };

    const { container } = await renderAct(
      <FrameSizesLegend sizeMetrics={allDisabled} onToggleMetric={vi.fn()} />,
    );

    const activeItems = container.querySelectorAll(".legend-item.active");
    expect(activeItems).toHaveLength(0);
  });

  it("should handle all metrics enabled", async () => {
    const allEnabled: SizeMetrics = {
      showBitrateBar: true,
      showBitrateCurve: true,
      showAvgSize: true,
      showMinSize: true,
      showMaxSize: true,
      showMovingAvg: true,
      showBlockMinQP: true,
      showBlockMaxQP: true,
    };

    const { container } = await renderAct(
      <FrameSizesLegend sizeMetrics={allEnabled} onToggleMetric={vi.fn()} />,
    );

    const activeItems = container.querySelectorAll(".legend-item.active");
    expect(activeItems).toHaveLength(8);
  });

  it("starts right below its anchor, right-aligned to it (#712)", async () => {
    vi.useFakeTimers();
    try {
      const anchor = document.createElement("button");
      anchor.getBoundingClientRect = () =>
        ({ left: 1020, right: 1092, top: 86, bottom: 110 }) as DOMRect;
      await renderAct(
        <FrameSizesLegend
          sizeMetrics={mockSizeMetrics}
          onToggleMetric={vi.fn()}
          anchorRef={{ current: anchor }}
        />,
      );
      await act(async () => {
        vi.runAllTimers();
      });
      const panel = document.querySelector<HTMLElement>(
        ".frame-sizes-legend.floating",
      )!;
      expect(panel.style.left).toBe(`${1092 - 160}px`);
      expect(panel.style.top).toBe("114px");
    } finally {
      vi.useRealTimers();
    }
  });

  it("an anchor near the left edge keeps the panel 8px inside the window", async () => {
    vi.useFakeTimers();
    try {
      const anchor = document.createElement("button");
      anchor.getBoundingClientRect = () =>
        ({ left: 0, right: 40, top: 0, bottom: 20 }) as DOMRect;
      await renderAct(
        <FrameSizesLegend
          sizeMetrics={mockSizeMetrics}
          onToggleMetric={vi.fn()}
          anchorRef={{ current: anchor }}
        />,
      );
      await act(async () => {
        vi.runAllTimers();
      });
      expect(
        document.querySelector<HTMLElement>(".frame-sizes-legend.floating")!
          .style.left,
      ).toBe("8px");
    } finally {
      vi.useRealTimers();
    }
  });
});

// #560: the document mousemove/mouseup listeners that exist only while dragging.
describe("FrameSizesLegend drag listeners", () => {
  const move = (x: number, y: number) =>
    act(() => {
      document.dispatchEvent(
        new MouseEvent("mousemove", { clientX: x, clientY: y }),
      );
    });
  const up = () =>
    act(() => {
      document.dispatchEvent(new MouseEvent("mouseup"));
    });

  it.each([false, true])(
    "subscribes on drag start, follows the pointer, unsubscribes on mouseup (strict=%s)",
    async (strict) => {
      const t = trackListeners();
      try {
        const { container } = await renderAct(
          <FrameSizesLegend
            sizeMetrics={mockSizeMetrics}
            onToggleMetric={vi.fn()}
          />,
          { reactStrictMode: strict },
        );
        const legend = container.querySelector(
          ".frame-sizes-legend",
        ) as HTMLElement;
        const x0 = parseFloat(legend.style.left);
        const y0 = parseFloat(legend.style.top);
        expect(t.added("document", "mousemove")).toBe(0);
        // mousedown outside the handle does not start a drag
        fireEvent.mouseDown(container.querySelector(".legend-content")!);
        expect(t.added("document", "mousemove")).toBe(0);
        fireEvent.mouseDown(container.querySelector(".legend-drag-handle")!, {
          clientX: x0 + 10,
          clientY: y0 + 10,
        });
        expect(t.live("document", "mousemove")).toBe(1);
        expect(t.live("document", "mouseup")).toBe(1);
        expect(legend.style.cursor).toBe("grabbing");
        move(110, 120);
        expect(parseFloat(legend.style.left)).toBe(100);
        expect(parseFloat(legend.style.top)).toBe(110);
        up();
        expect(legend.style.cursor).toBe("default");
        t.expectAllRemoved("document", ["mousemove", "mouseup"]);
        move(300, 300);
        expect(parseFloat(legend.style.left)).toBe(100);
      } finally {
        t.restore();
      }
    },
  );

  it("removes both listeners when unmounted mid-drag", async () => {
    const t = trackListeners();
    try {
      const { container, unmount } = await renderAct(
        <FrameSizesLegend
          sizeMetrics={mockSizeMetrics}
          onToggleMetric={vi.fn()}
        />,
      );
      fireEvent.mouseDown(container.querySelector(".legend-drag-handle")!, {
        clientX: 10,
        clientY: 10,
      });
      unmount();
      t.expectAllRemoved("document", ["mousemove", "mouseup"]);
      expect(() => move(50, 50)).not.toThrow();
    } finally {
      t.restore();
    }
  });
});
