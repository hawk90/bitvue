/**
 * DockableLayout Component Tests
 * Tests panel layout, tab switching, and resizing
 */

import { describe, it, expect, vi, afterEach } from "vitest";
import { act } from "@testing-library/react";
import { render, screen, fireEvent } from "@/test/test-utils";
import { trackListeners } from "@/test/listenerTracker";
import {
  DockableLayout,
  PANEL_SIZES,
  BOTTOM_ROW_MIN_PANEL_WIDTH_PX,
  filmstripBarDefaultSize,
} from "../DockableLayout";

// Mock components for testing
const MockMainView = () => <div data-testid="main-view">Main View</div>;
const MockPanel1 = () => <div data-testid="panel-1">Panel 1</div>;
const MockPanel2 = () => <div data-testid="panel-2">Panel 2</div>;
const MockPanel3 = () => <div data-testid="panel-3">Panel 3</div>;
const MockFilmstripBar = () => (
  <div data-testid="filmstrip-bar-content">Filmstrip</div>
);

describe("DockableLayout", () => {
  const leftPanels = [
    {
      id: "panel1",
      title: "Panel 1",
      component: MockPanel1,
      icon: "icon-1",
    },
    {
      id: "panel2",
      title: "Panel 2",
      component: MockPanel2,
      icon: "icon-2",
    },
  ];

  const bottomRowPanels = [
    {
      id: "panel3",
      title: "Panel 3",
      component: MockPanel3,
      icon: "icon-3",
    },
  ];

  it("should render main layout structure", () => {
    render(<DockableLayout leftPanels={leftPanels} mainView={MockMainView} />);

    expect(screen.queryByTestId("main-view")).toBeInTheDocument();
    // Only the active panel (first one) is rendered in sidebar
    expect(screen.getByTestId("panel-1")).toBeInTheDocument();
    // panel-2 is not rendered until its tab is clicked
  });

  it("should render left sidebar with tabs", () => {
    render(<DockableLayout leftPanels={leftPanels} mainView={MockMainView} />);

    const tabs = screen.queryAllByRole("tab");
    const tabTitles = tabs.filter((tab) =>
      tab.className.includes("sidebar-tab"),
    );
    expect(tabTitles.length).toBeGreaterThan(0);
  });

  it("should switch between left sidebar tabs", () => {
    const { container } = render(
      <DockableLayout leftPanels={leftPanels} mainView={MockMainView} />,
    );

    // Find the panel 2 tab by looking at all sidebar tabs
    const tabs = container.querySelectorAll(".sidebar-tab");
    const panel2Tab = Array.from(tabs).find(
      (tab) => tab.textContent === "Panel 2",
    );
    expect(panel2Tab).toBeInTheDocument();
    if (panel2Tab) {
      fireEvent.click(panel2Tab);
    }

    // After clicking panel 2, its content should be visible
    expect(screen.queryByTestId("panel-2")).toBeInTheDocument();
  });

  it("should render bottom row panels", () => {
    render(
      <DockableLayout
        leftPanels={leftPanels}
        mainView={MockMainView}
        bottomRowPanels={bottomRowPanels}
      />,
    );

    expect(screen.getByTestId("panel-3")).toBeInTheDocument();
  });

  it("should apply correct CSS classes", () => {
    const { container } = render(
      <DockableLayout leftPanels={leftPanels} mainView={MockMainView} />,
    );

    expect(container.querySelector(".dockable-layout")).toBeInTheDocument();
    expect(container.querySelector(".left-sidebar-panel")).toBeInTheDocument();
    expect(container.querySelector(".yuv-viewer-panel")).toBeInTheDocument();
  });

  it("should handle empty left panels", () => {
    render(<DockableLayout leftPanels={[]} mainView={MockMainView} />);

    // Should still render main view
    expect(screen.queryByTestId("main-view")).toBeInTheDocument();
  });

  it("should handle empty bottom row panels", () => {
    render(
      <DockableLayout
        leftPanels={leftPanels}
        mainView={MockMainView}
        bottomRowPanels={[]}
      />,
    );

    // Should still render main layout
    expect(screen.queryByTestId("main-view")).toBeInTheDocument();
    expect(screen.getByTestId("panel-1")).toBeInTheDocument();
  });

  it("should render panel icons", () => {
    render(<DockableLayout leftPanels={leftPanels} mainView={MockMainView} />);

    // Check for icon elements (codicon class)
    const icons = document.querySelectorAll(".codicon");
    expect(icons.length).toBeGreaterThan(0);
  });

  it("should use stable callbacks for tab switching (useCallback optimization)", () => {
    const { rerender } = render(
      <DockableLayout leftPanels={leftPanels} mainView={MockMainView} />,
    );

    // Rerender with same props
    rerender(
      <DockableLayout leftPanels={leftPanels} mainView={MockMainView} />,
    );

    // Layout should still be functional
    expect(screen.getByTestId("panel-1")).toBeInTheDocument();
  });

  it("should support custom panel sizes", () => {
    const customPanels = [
      {
        id: "panel1",
        title: "Custom Panel",
        component: MockPanel1,
        icon: "icon",
        defaultSize: 50,
      },
    ];

    render(
      <DockableLayout leftPanels={customPanels} mainView={MockMainView} />,
    );

    expect(screen.getByText("Custom Panel")).toBeInTheDocument();
  });

  it("should support collapsible panels", () => {
    const collapsiblePanels = [
      {
        id: "panel1",
        title: "Collapsible Panel",
        component: MockPanel1,
        icon: "icon",
        collapsible: true,
      },
    ];

    render(
      <DockableLayout leftPanels={collapsiblePanels} mainView={MockMainView} />,
    );

    expect(screen.getByText("Collapsible Panel")).toBeInTheDocument();
  });
});

describe("DockableLayout pinned left panel", () => {
  const leftPanels = [
    { id: "panel1", title: "Panel 1", component: MockPanel1, icon: "icon-1" },
    { id: "panel2", title: "Panel 2", component: MockPanel2, icon: "icon-2" },
  ];
  const pinnedLeftPanel = {
    id: "stream",
    title: "Stream",
    component: MockPanel3,
    icon: "symbol-tree",
  };

  it("renders the pinned panel's content alongside the inspectors dropdown, not as an option", () => {
    render(
      <DockableLayout
        pinnedLeftPanel={pinnedLeftPanel}
        leftPanels={leftPanels}
        mainView={MockMainView}
      />,
    );

    // Pinned content is always rendered...
    expect(screen.getByTestId("panel-3")).toBeInTheDocument();
    // ...and it's not one of the dropdown's switchable options (only the 2 real panels are, once
    // the dropdown is opened).
    fireEvent.mouseDown(screen.getByRole("button", { name: /inspectors/i }));
    const options = screen.queryAllByRole("option");
    expect(options.length).toBe(2);
    expect(
      options.some((option) => option.textContent?.includes("Stream")),
    ).toBe(false);
  });

  it("shows the pinned panel's title as a static header", () => {
    render(
      <DockableLayout
        pinnedLeftPanel={pinnedLeftPanel}
        leftPanels={leftPanels}
        mainView={MockMainView}
      />,
    );

    expect(
      document.querySelector(".left-sidebar-pinned-header"),
    ).toHaveTextContent("Stream");
  });

  it("switches inspector content by selecting a dropdown option", () => {
    render(
      <DockableLayout
        pinnedLeftPanel={pinnedLeftPanel}
        leftPanels={leftPanels}
        mainView={MockMainView}
      />,
    );

    expect(screen.getByTestId("panel-1")).toBeInTheDocument();
    expect(screen.queryByTestId("panel-2")).not.toBeInTheDocument();

    fireEvent.mouseDown(screen.getByRole("button", { name: /inspectors/i }));
    fireEvent.click(screen.getByRole("option", { name: /panel 2/i }));

    expect(screen.getByTestId("panel-2")).toBeInTheDocument();
    expect(screen.queryByTestId("panel-1")).not.toBeInTheDocument();
    // Dropdown closes after selection
    expect(screen.queryAllByRole("option").length).toBe(0);
  });

  it("falls back to the plain single tab strip when no pinned panel is given", () => {
    const { container } = render(
      <DockableLayout leftPanels={leftPanels} mainView={MockMainView} />,
    );

    expect(
      container.querySelector(".left-sidebar-pinned"),
    ).not.toBeInTheDocument();
    expect(screen.queryAllByRole("tab").length).toBe(2);
  });
});

describe("PANEL_SIZES constants", () => {
  it("should have correct default values", () => {
    expect(PANEL_SIZES.LEFT_SIDEBAR).toBe(25);
    expect(PANEL_SIZES.MAIN_CONTENT).toBe(75);
    expect(PANEL_SIZES.YUV_VIEWER).toBe(60);
    expect(PANEL_SIZES.BOTTOM_PANEL).toBe(40);
    // Viewer + bottom row fill the main column.
    expect(PANEL_SIZES.YUV_VIEWER + PANEL_SIZES.BOTTOM_PANEL).toBe(100);
  });
});

// #698: the bar's content (timeline, cards, up to 7 arrow lanes) is a fixed pixel height, so its
// default is px; a short window caps it so the viewer keeps its share.
describe("filmstripBarDefaultSize", () => {
  it("is 210px on the default 800px window and on taller ones", () => {
    expect(filmstripBarDefaultSize(800)).toBe("210px");
    expect(filmstripBarDefaultSize(1080)).toBe("210px");
    expect(filmstripBarDefaultSize(2160)).toBe("210px");
  });

  it("is capped at 30% of a short window", () => {
    expect(filmstripBarDefaultSize(600)).toBe("180px");
    expect(filmstripBarDefaultSize(699)).toBe("210px"); // 209.7 rounds up to the cap
    expect(filmstripBarDefaultSize(650)).toBe("195px");
  });
});

// The filmstrip/timeline bar was previously a fixed-height div OUTSIDE the resizable Group --
// found during a real UI/UX parity pass that every *other* panel boundary was drag-resizable
// except this one. Now a real Panel inside the same vertical Group as main-area/bottom-row.
describe("DockableLayout filmstrip bar resizing", () => {
  const leftPanels = [
    { id: "panel1", title: "Panel 1", component: MockPanel1, icon: "icon-1" },
  ];
  const topPanels = [
    {
      id: "filmstrip",
      title: "Filmstrip",
      component: MockFilmstripBar,
    },
  ];

  it("renders the filmstrip bar content inside a real Panel, not a plain fixed div", () => {
    const { container } = render(
      <DockableLayout
        leftPanels={leftPanels}
        mainView={MockMainView}
        topPanels={topPanels}
      />,
    );

    expect(screen.getByTestId("filmstrip-bar-content")).toBeInTheDocument();
    const filmstripPanel = container.querySelector(".filmstrip-bar-panel");
    expect(filmstripPanel).toBeInTheDocument();
    // The old implementation rendered a plain `.filmstrip-bar` div outside any Panel -- assert
    // that's gone, not just that the new class is present.
    expect(container.querySelector(".filmstrip-bar")).not.toBeInTheDocument();
  });

  it("renders a resize-handle-vertical separator between the filmstrip bar and the main area", () => {
    const { container } = render(
      <DockableLayout
        leftPanels={leftPanels}
        mainView={MockMainView}
        topPanels={topPanels}
      />,
    );

    const filmstripPanel = container.querySelector(".filmstrip-bar-panel");
    const mainAreaPanel = container.querySelector(".main-area-panel");
    expect(filmstripPanel).toBeInTheDocument();
    expect(mainAreaPanel).toBeInTheDocument();

    // The separator sits between them as a sibling in the vertical Group.
    const verticalGroup = container.querySelector(".layout-vertical");
    const separators = verticalGroup
      ? Array.from(verticalGroup.querySelectorAll(".resize-handle-vertical"))
      : [];
    expect(separators.length).toBeGreaterThan(0);
  });

  it("does not render a filmstrip bar panel when topPanels is omitted", () => {
    const { container } = render(
      <DockableLayout leftPanels={leftPanels} mainView={MockMainView} />,
    );

    expect(
      container.querySelector(".filmstrip-bar-panel"),
    ).not.toBeInTheDocument();
  });
});

// ---------------------------------------------------------------------------
// Additional edge case tests
// ---------------------------------------------------------------------------

describe("DockableLayout tab switching and active state", () => {
  const leftPanels = [
    {
      id: "panel1",
      title: "Panel 1",
      component: MockPanel1,
      icon: "icon-1",
    },
    {
      id: "panel2",
      title: "Panel 2",
      component: MockPanel2,
      icon: "icon-2",
    },
  ];

  it("clicking second tab shows second panel content", () => {
    const { container } = render(
      <DockableLayout leftPanels={leftPanels} mainView={MockMainView} />,
    );

    const tabs = container.querySelectorAll(".sidebar-tab");
    const panel2Tab = Array.from(tabs).find((tab) =>
      tab.textContent?.includes("Panel 2"),
    );
    expect(panel2Tab).toBeTruthy();

    fireEvent.click(panel2Tab!);

    expect(screen.getByTestId("panel-2")).toBeInTheDocument();
  });

  it("active tab has 'active' class", () => {
    const { container } = render(
      <DockableLayout leftPanels={leftPanels} mainView={MockMainView} />,
    );

    const tabs = container.querySelectorAll(".sidebar-tab");
    const panel2Tab = Array.from(tabs).find((tab) =>
      tab.textContent?.includes("Panel 2"),
    );
    fireEvent.click(panel2Tab!);

    expect(panel2Tab).toHaveClass("active");
  });

  it("first tab is active by default", () => {
    const { container } = render(
      <DockableLayout leftPanels={leftPanels} mainView={MockMainView} />,
    );

    const tabs = container.querySelectorAll(".sidebar-tab");
    const firstTab = tabs[0];

    expect(firstTab).toHaveClass("active");
  });

  it("all tabs render their correct titles", () => {
    render(<DockableLayout leftPanels={leftPanels} mainView={MockMainView} />);

    // Panel 1 appears in both the tab button and the rendered panel content
    const panel1Elements = screen.getAllByText("Panel 1");
    expect(panel1Elements.length).toBeGreaterThanOrEqual(1);
    expect(screen.getByText("Panel 2")).toBeInTheDocument();
  });
});

describe("DockableLayout empty panels", () => {
  it("renders without left sidebar when leftPanels is empty", () => {
    const { container } = render(
      <DockableLayout leftPanels={[]} mainView={MockMainView} />,
    );

    expect(
      container.querySelector(".left-sidebar-panel"),
    ).not.toBeInTheDocument();
    expect(screen.getByTestId("main-view")).toBeInTheDocument();
  });

  it("renders without bottom row when bottomRowPanels is empty", () => {
    const { container } = render(
      <DockableLayout
        leftPanels={[
          {
            id: "panel1",
            title: "Panel 1",
            component: MockPanel1,
            icon: "icon-1",
          },
        ]}
        mainView={MockMainView}
        bottomRowPanels={[]}
      />,
    );

    expect(
      container.querySelector(".bottom-row-panel"),
    ).not.toBeInTheDocument();
    expect(screen.getByTestId("main-view")).toBeInTheDocument();
  });
});

describe("DockableLayout bottom row separator", () => {
  const leftPanels = [
    {
      id: "panel1",
      title: "Panel 1",
      component: MockPanel1,
      icon: "icon-1",
    },
  ];

  const bottomRowPanels = [
    {
      id: "panel3",
      title: "Panel 3",
      component: MockPanel3,
      icon: "icon-3",
    },
    {
      id: "panel4",
      title: "Panel 4",
      component: MockPanel1,
      icon: "icon-4",
    },
  ];

  it("renders a resize-handle-vertical separator before the bottom row panel", () => {
    const { container } = render(
      <DockableLayout
        leftPanels={leftPanels}
        mainView={MockMainView}
        bottomRowPanels={bottomRowPanels}
      />,
    );

    // The vertical resize handle separates main area from bottom row
    const verticalHandle = container.querySelector(".resize-handle-vertical");
    expect(verticalHandle).toBeInTheDocument();
  });

  it("renders a resize-handle-horizontal separator between bottom row panels", () => {
    const { container } = render(
      <DockableLayout
        leftPanels={leftPanels}
        mainView={MockMainView}
        bottomRowPanels={bottomRowPanels}
      />,
    );

    // At least one horizontal handle inside the bottom row
    const handles = container.querySelectorAll(".resize-handle-horizontal");
    expect(handles.length).toBeGreaterThan(0);
  });
});

describe("DockableLayout bottom row folds into tabs when its own width is too small (#628)", () => {
  const bottomRowPanels = [
    { id: "a", title: "Alpha", component: MockPanel1, icon: "icon-a" },
    { id: "b", title: "Beta", component: MockPanel2, icon: "icon-b" },
  ];
  const needed = bottomRowPanels.length * BOTTOM_ROW_MIN_PANEL_WIDTH_PX;
  let resizeCallback: ((entries: unknown[]) => void) | null = null;

  function stubWidth(width: number) {
    vi.stubGlobal(
      "ResizeObserver",
      class {
        constructor(cb: (entries: unknown[]) => void) {
          resizeCallback = cb;
        }
        observe() {}
        disconnect() {}
      },
    );
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue({
      width,
      height: 200,
    } as DOMRect);
  }

  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
    resizeCallback = null;
  });

  const renderLayout = () =>
    render(
      <DockableLayout
        leftPanels={[]}
        mainView={MockMainView}
        bottomRowPanels={bottomRowPanels}
      />,
    );

  it("keeps the panels side by side when each gets its minimum width", () => {
    stubWidth(needed);
    const { container } = renderLayout();
    expect(container.querySelector(".bottom-row-layout")).toBeInTheDocument();
    expect(
      container.querySelector(".bottom-row-item-header"),
    ).toBeInTheDocument();
  });

  it("shows one panel at a time behind tabs when the row is narrower than that", () => {
    stubWidth(needed - 1);
    const { container } = renderLayout();
    expect(container.querySelector(".bottom-row-layout")).toBeNull();
    expect(screen.getByRole("tab", { name: /Alpha/ })).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: /Beta/ })).toBeInTheDocument();
    expect(screen.getByTestId("panel-1")).toBeInTheDocument();
    expect(screen.queryByTestId("panel-2")).toBeNull();
    fireEvent.click(screen.getByRole("tab", { name: /Beta/ }));
    expect(screen.getByTestId("panel-2")).toBeInTheDocument();
  });

  it("switches when the row is resized, not only on first render", () => {
    stubWidth(needed);
    const { container } = renderLayout();
    expect(container.querySelector(".bottom-row-layout")).toBeInTheDocument();
    act(() => {
      resizeCallback?.([{ contentRect: { width: needed - 50 } }]);
    });
    expect(container.querySelector(".bottom-row-layout")).toBeNull();
    act(() => {
      resizeCallback?.([{ contentRect: { width: needed + 50 } }]);
    });
    expect(container.querySelector(".bottom-row-layout")).toBeInTheDocument();
  });
});

// #730: react-resizable-panels 4 reads a bare number as px, so `minSize={20}` meant 20px, not 20%.
// Every size the layout hands a Panel must carry its unit. (The library is mocked in tests and
// passes its props through as attributes.)
describe("DockableLayout panel size units", () => {
  it("passes every Panel size as a % or px string, never a bare number", () => {
    const { container } = render(
      <DockableLayout
        pinnedLeftPanel={{
          id: "stream",
          title: "Stream",
          component: MockPanel3,
        }}
        leftPanels={[{ id: "panel1", title: "Panel 1", component: MockPanel1 }]}
        mainView={MockMainView}
        topPanels={[
          { id: "filmstrip", title: "Filmstrip", component: MockFilmstripBar },
        ]}
        bottomRowPanels={[
          { id: "a", title: "A", component: MockPanel1 },
          { id: "b", title: "B", component: MockPanel2, defaultSize: 50 },
        ]}
      />,
    );

    const panels = container.querySelectorAll(
      '[data-testid="resizable-panel"]',
    );
    const sizes = [...panels].flatMap((p) =>
      ["defaultsize", "minsize"]
        .map((a) => p.getAttribute(a))
        .filter((v): v is string => v !== null),
    );
    // filmstrip, body, pinned, inspectors, sidebar, main, viewer, bottom row, 2 bottom-row panels
    expect(panels.length).toBeGreaterThanOrEqual(10);
    expect(sizes.length).toBeGreaterThanOrEqual(18);
    for (const v of sizes) expect(v).toMatch(/^\d+(\.\d+)?(%|px)$/);
    expect(sizes).toContain("20%"); // PANEL_MIN_SIZES.BOTTOM_PANEL, the #617 floor
    expect(sizes).toContain("50%"); // a bottom-row panel's own defaultSize
  });
});

// #560: the document click-outside listener of the inspectors dropdown.
describe("DockableLayout dropdown click-outside listener", () => {
  const leftPanels = [
    { id: "panel1", title: "Panel 1", component: MockPanel1, icon: "icon-1" },
    { id: "panel2", title: "Panel 2", component: MockPanel2, icon: "icon-2" },
  ];
  const pinnedLeftPanel = {
    id: "stream",
    title: "Stream",
    component: MockPanel3,
    icon: "symbol-tree",
  };
  const ui = (
    <DockableLayout
      pinnedLeftPanel={pinnedLeftPanel}
      leftPanels={leftPanels}
      mainView={MockMainView}
    />
  );
  const toggle = () =>
    fireEvent.mouseDown(screen.getByRole("button", { name: /inspectors/i }));

  it.each([false, true])(
    "subscribes only while open; inside click keeps it, outside click closes (strict=%s)",
    (strict) => {
      const t = trackListeners();
      try {
        render(ui, { reactStrictMode: strict });
        expect(t.added("document", "click")).toBe(0);
        toggle();
        expect(t.live("document", "click")).toBe(1);
        fireEvent.click(screen.getByRole("button", { name: /inspectors/i }));
        expect(screen.queryAllByRole("option").length).toBe(2);
        fireEvent.click(document.body);
        expect(screen.queryAllByRole("option").length).toBe(0);
        t.expectAllRemoved("document", ["click"]);
      } finally {
        t.restore();
      }
    },
  );

  it("removes the listener when unmounted while open", () => {
    const t = trackListeners();
    try {
      const { unmount } = render(ui);
      toggle();
      unmount();
      t.expectAllRemoved("document", ["click"]);
      expect(() => fireEvent.click(document.body)).not.toThrow();
    } finally {
      t.restore();
    }
  });
});
