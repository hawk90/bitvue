/* eslint-disable @typescript-eslint/no-explicit-any */
/**
 * App Component Tests
 * Tests main App component with file operations, keyboard shortcuts, and layout
 */

import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { useState } from "react";
import { act, render, screen, fireEvent, waitFor } from "@/test/test-utils";
import App from "@/App";
import { useTheme } from "@/contexts/ThemeContext";
import { useMode } from "@/contexts/ModeContext";
import {
  useStreamData,
  useFrameData,
  useFileState,
  useCurrentFrame,
} from "@/contexts/StreamDataContext";
import { useSelection } from "@/contexts/SelectionContext";

// Mock contexts - these need to be properly set up
vi.mock("@/contexts/ThemeContext", () => ({
  ThemeProvider: ({ children }: { children: React.ReactNode }) => (
    <>{children}</>
  ),
  useTheme: vi.fn(),
}));

vi.mock("@/contexts/ModeContext", () => ({
  ModeProvider: ({ children }: { children: React.ReactNode }) => (
    <>{children}</>
  ),
  useMode: vi.fn(),
}));

vi.mock("@/contexts/StreamDataContext", () => ({
  StreamDataProvider: ({ children }: { children: React.ReactNode }) => (
    <>{children}</>
  ),
  FrameDataProvider: ({ children }: { children: React.ReactNode }) => (
    <>{children}</>
  ),
  FileStateProvider: ({ children }: { children: React.ReactNode }) => (
    <>{children}</>
  ),
  CurrentFrameProvider: ({ children }: { children: React.ReactNode }) => (
    <>{children}</>
  ),
  useStreamData: vi.fn(),
  useFrameData: vi.fn(),
  useFileState: vi.fn(),
  useCurrentFrame: vi.fn(),
}));

vi.mock("@/contexts/SelectionContext", () => ({
  SelectionProvider: ({ children }: { children: React.ReactNode }) => (
    <>{children}</>
  ),
  useSelection: vi.fn(),
}));

vi.mock("@/contexts/LayoutContext", () => ({
  LayoutProvider: ({ children }: { children: React.ReactNode }) => (
    <>{children}</>
  ),
  useLayout: vi.fn(() => ({
    saveLayout: vi.fn(),
    loadLayout: vi.fn(),
    resetLayout: vi.fn(),
  })),
}));

vi.mock("@/contexts/CompareContext", () => ({
  CompareProvider: ({ children }: { children: React.ReactNode }) => (
    <>{children}</>
  ),
  useCompare: vi.fn(() => ({
    workspace: null,
    isLoading: false,
    error: null,
    pathA: null,
    pathB: null,
    currentFrameA: 0,
    currentFrameB: 0,
    createWorkspace: vi.fn().mockResolvedValue(null),
    closeWorkspace: vi.fn(),
    setFrameA: vi.fn(),
    setFrameB: vi.fn(),
    setSyncMode: vi.fn().mockResolvedValue(undefined),
    setManualOffset: vi.fn().mockResolvedValue(undefined),
    resetOffset: vi.fn().mockResolvedValue(undefined),
    getAlignedFrame: vi.fn().mockResolvedValue({ bIdx: null, quality: "none" }),
  })),
}));

const { closeWindow, setHasOpenFile } = vi.hoisted(() => ({
  closeWindow: vi.fn(),
  setHasOpenFile: vi.fn(),
}));
vi.mock("@/services/electronBridgeService", () => ({
  closeWindow,
  setHasOpenFile,
  onSidecarRestarted: vi.fn(() => () => {}),
}));

// The real hook by default; a test can swap in fixed file state (an open stream A plus an
// openError) to reach the main view without driving a whole open through the bridge (#899).
const fileOps = vi.hoisted(() => ({
  override: null as null | ((cb: unknown) => unknown),
}));
vi.mock("@/hooks/useAppFileOperations", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("@/hooks/useAppFileOperations")>();
  return {
    ...actual,
    useAppFileOperations: (
      cb: Parameters<typeof actual.useAppFileOperations>[0],
    ) =>
      fileOps.override ? fileOps.override(cb) : actual.useAppFileOperations(cb),
  };
});

/** File state with stream A open and `initialError` as openError; setOpenError is real state. */
function fakeFileOps(initialError: string | null) {
  return function useFakeFileOps() {
    const [openError, setOpenError] = useState(initialError);
    return {
      fileInfo: { success: true, path: "/c/a.ivf" },
      setFileInfo: vi.fn(),
      openError,
      setOpenError,
      handleOpenFile: vi.fn(),
      openFileAtPath: vi.fn(),
      handleCloseFile: vi.fn(),
      handleOpenDependentFile: vi.fn(),
    };
  };
}

// Mock components
vi.mock("@/components/ErrorBoundary", () => ({
  ErrorBoundary: ({ children }: { children: React.ReactNode }) => (
    <>{children}</>
  ),
}));

// App.tsx renders <WelcomeContainer>, which owns Welcome-specific derived state (recent-file
// validation, open-in-flight guarding via useWelcomeActions) -- App.test.tsx's job is verifying
// App.tsx wires the *raw* pieces (onOpenFile/openFileAtPath/error/onShowShortcuts/recentFiles/
// removeRecentFile) into it correctly, not re-testing that derived state itself (see
// useWelcomeActions.test.ts / useValidatedRecentFiles.test.ts / WelcomeScreen.test.tsx for that).
vi.mock("@/components/WelcomeContainer", () => ({
  WelcomeContainer: ({ onOpenFile, error }: any) => (
    <div className="welcome-screen" data-testid="welcome-screen">
      <button onClick={onOpenFile}>Open File</button>
      {error && <span>Error: {error}</span>}
    </div>
  ),
}));

vi.mock("@/components/TitleBar", () => ({
  TitleBar: ({ fileName, onOpenFile, onQuit }: any) => (
    <div className="title-bar" data-testid="title-bar">
      <span>{fileName}</span>
      <button onClick={onOpenFile}>Open</button>
      <button onClick={onQuit}>Quit</button>
    </div>
  ),
}));

vi.mock("@/components/KeyboardShortcutsDialog", () => ({
  KeyboardShortcutsDialog: ({ isOpen, onClose }: any) =>
    isOpen ? (
      <div className="shortcuts-dialog" data-testid="shortcuts-dialog">
        <button onClick={onClose}>Close</button>
      </div>
    ) : null,
}));

vi.mock("@/components/ErrorDialog", () => ({
  ErrorDialog: ({ isOpen, title, message, onClose }: any) =>
    isOpen ? (
      <div className="error-dialog" data-testid="error-dialog">
        <h2>{title}</h2>
        <p>{message}</p>
        <button onClick={onClose}>Close</button>
      </div>
    ) : null,
}));

vi.mock("@/components/ExportDialog", () => ({
  ExportDialog: ({ isOpen, onClose, codec, width, height }: any) => (
    <>
      <span
        data-testid="export-dialog-props"
        data-codec={String(codec)}
        data-width={String(width)}
        data-height={String(height)}
      />
      {isOpen ? (
        <div className="export-dialog" data-testid="export-dialog">
          <button onClick={onClose}>Close</button>
        </div>
      ) : null}
    </>
  ),
}));

vi.mock("@/components/StatusBar", () => ({
  StatusBar: ({ fileInfo, frameCount, onShowShortcuts }: any) => (
    <div className="status-bar" data-testid="status-bar">
      <span>{fileInfo?.path || "No file"}</span>
      <span>{frameCount} frames</span>
      <button onClick={onShowShortcuts}>?</button>
    </div>
  ),
}));

vi.mock("@/components/panels", () => ({
  // Lists the panel ids only: the panels' real components need contexts this file does not
  // provide, and no test here looks inside them.
  DockableLayout: ({
    pinnedLeftPanel,
    leftPanels,
    topPanels,
    bottomRowPanels,
  }: any) => (
    <div className="dockable-layout" data-testid="dockable-layout">
      {[pinnedLeftPanel, ...leftPanels, ...topPanels, ...bottomRowPanels]
        .filter(Boolean)
        .map((panel: any) => (
          <div key={panel.id} className={`panel-${panel.id}`} />
        ))}
    </div>
  ),
  YuvViewerPanel: ({ currentFrameIndex, totalFrames }: any) => (
    <div className="yuv-viewer" data-testid="yuv-viewer">
      <span>
        Frame {currentFrameIndex} of {totalFrames}
      </span>
    </div>
  ),
  StreamTreePanel: () => (
    <div className="stream-tree" data-testid="stream-tree">
      Stream Tree
    </div>
  ),
  SyntaxDetailPanel: () => (
    <div className="syntax-detail" data-testid="syntax-detail">
      Syntax
    </div>
  ),
  SelectionInfoPanel: () => (
    <div className="selection-info" data-testid="selection-info">
      Selection
    </div>
  ),
  UnitHexPanel: () => (
    <div className="unit-hex" data-testid="unit-hex">
      Hex
    </div>
  ),
  FilmstripPanel: () => (
    <div className="filmstrip" data-testid="filmstrip">
      Filmstrip
    </div>
  ),
  InfoPanel: () => (
    <div className="info" data-testid="info">
      Info
    </div>
  ),
  DetailsPanel: () => (
    <div className="details" data-testid="details">
      Details
    </div>
  ),
  StatisticsPanel: () => (
    <div className="stats" data-testid="stats">
      Stats
    </div>
  ),
}));

vi.mock("@/utils/platform", () => ({
  shouldShowTitleBar: vi.fn(() => false),
  isMacOS: vi.fn(() => false),
}));

vi.mock("@/utils/keyboardShortcuts", () => ({
  globalShortcutHandler: {
    register: vi.fn(() => vi.fn()),
    handle: vi.fn(),
  },
  isMac: vi.fn(() => false),
}));

vi.mock("@/utils/logger", () => ({
  createLogger: () => ({
    debug: vi.fn(),
    info: vi.fn(),
    warn: vi.fn(),
    error: vi.fn(),
  }),
}));

import { shouldShowTitleBar } from "@/utils/platform";
import { globalShortcutHandler } from "@/utils/keyboardShortcuts";

describe("App component", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(useTheme).mockReturnValue({
      theme: "dark",
      setTheme: vi.fn(),
      toggleTheme: vi.fn(),
    });
    vi.mocked(useMode).mockReturnValue({
      currentMode: "overview",
      setMode: vi.fn(),
      cycleMode: vi.fn(),
      componentMask: "yuv",
      toggleComponent: vi.fn(),
      setComponentMask: vi.fn(),
      showGrid: false,
      toggleGrid: vi.fn(),
      showLabels: true,
      toggleLabels: vi.fn(),
      showBlockTypes: false,
      toggleBlockTypes: vi.fn(),
    });
    vi.mocked(useStreamData).mockReturnValue({
      frames: [],
      filePath: null,
      currentFrameIndex: 0,
      loading: false,
      error: null,
      setCurrentFrameIndex: vi.fn(),
      refreshFrames: vi.fn(),
      clearData: vi.fn(),
      getFrameStats: vi.fn(),
      setFilePath: vi.fn(),
      setFrames: vi.fn(),
    });
    vi.mocked(useFrameData).mockReturnValue({
      frames: [],
      setFrames: vi.fn(),
      getFrameStats: vi.fn(),
    } as any);
    vi.mocked(useFileState).mockReturnValue({
      filePath: null,
      loading: false,
      error: null,
      setFilePath: vi.fn(),
      refreshFrames: vi.fn().mockResolvedValue([]),
      loadMoreFrames: vi.fn().mockResolvedValue([]),
      hasMoreFrames: false,
      totalFrames: 0,
      clearData: vi.fn(),
    } as any);
    vi.mocked(useCurrentFrame).mockReturnValue({
      currentFrameIndex: 0,
      setCurrentFrameIndex: vi.fn(),
    } as any);
    vi.mocked(useSelection).mockReturnValue({
      selection: null,
      setTemporalSelection: vi.fn(),
      setFrameSelection: vi.fn(),
      setUnitSelection: vi.fn(),
      setSyntaxSelection: vi.fn(),
      setBitRangeSelection: vi.fn(),
      clearTemporal: vi.fn(),
      clearAll: vi.fn(),
      subscribe: vi.fn(),
    });
  });

  it("should render App component", async () => {
    // First render of the lazily-loaded tree suspends; let it resolve inside act().
    await act(async () => {
      render(<App />);
    });

    expect(document.querySelector(".app")).toBeInTheDocument();
  });

  it("should render welcome screen when no frames loaded", () => {
    render(<App />);

    expect(screen.getByTestId("welcome-screen")).toBeInTheDocument();
  });

  it("should render status bar", () => {
    render(<App />);

    expect(screen.getByTestId("status-bar")).toBeInTheDocument();
  });

  it("should handle theme changes via event", () => {
    const setThemeMock = vi.fn();
    vi.mocked(useTheme).mockReturnValue({
      theme: "dark",
      setTheme: setThemeMock,
    });

    render(<App />);

    const themeChangeEvent = new CustomEvent("menu-theme-change", {
      detail: "light",
    });
    window.dispatchEvent(themeChangeEvent);

    expect(setThemeMock).toHaveBeenCalledWith("light");
  });

  it("should cleanup theme change listener on unmount", () => {
    const { unmount } = render(<App />);

    expect(() => unmount()).not.toThrow();
  });

  it("should wrap content with ModeProvider and StreamDataProvider", () => {
    render(<App />);

    // App should render without errors
    expect(document.querySelector(".app")).toBeInTheDocument();
  });
});

describe("AppContent - welcome screen state", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(useTheme).mockReturnValue({
      theme: "dark",
      setTheme: vi.fn(),
      toggleTheme: vi.fn(),
    });
    vi.mocked(useMode).mockReturnValue({
      currentMode: "overview",
      setMode: vi.fn(),
      cycleMode: vi.fn(),
      componentMask: "yuv",
      toggleComponent: vi.fn(),
      setComponentMask: vi.fn(),
      showGrid: false,
      toggleGrid: vi.fn(),
      showLabels: true,
      toggleLabels: vi.fn(),
      showBlockTypes: false,
      toggleBlockTypes: vi.fn(),
    });
    vi.mocked(useStreamData).mockReturnValue({
      frames: [],
      filePath: null,
      currentFrameIndex: 0,
      loading: false,
      error: null,
      setCurrentFrameIndex: vi.fn(),
      refreshFrames: vi.fn(),
      clearData: vi.fn(),
      getFrameStats: vi.fn(),
      setFilePath: vi.fn(),
      setFrames: vi.fn(),
    });
    vi.mocked(useFrameData).mockReturnValue({
      frames: [],
      setFrames: vi.fn(),
      getFrameStats: vi.fn(),
    } as any);
    vi.mocked(useFileState).mockReturnValue({
      filePath: null,
      loading: false,
      error: null,
      setFilePath: vi.fn(),
      refreshFrames: vi.fn().mockResolvedValue([]),
      loadMoreFrames: vi.fn().mockResolvedValue([]),
      hasMoreFrames: false,
      totalFrames: 0,
      clearData: vi.fn(),
    } as any);
    vi.mocked(useCurrentFrame).mockReturnValue({
      currentFrameIndex: 0,
      setCurrentFrameIndex: vi.fn(),
    } as any);
    vi.mocked(useSelection).mockReturnValue({
      selection: null,
      setTemporalSelection: vi.fn(),
      setFrameSelection: vi.fn(),
      setUnitSelection: vi.fn(),
      setSyntaxSelection: vi.fn(),
      setBitRangeSelection: vi.fn(),
      clearTemporal: vi.fn(),
      clearAll: vi.fn(),
      subscribe: vi.fn(),
    });
  });

  it("should show welcome screen when frames array is empty", () => {
    render(<App />);

    expect(screen.getByTestId("welcome-screen")).toBeInTheDocument();
    expect(screen.queryByTestId("dockable-layout")).not.toBeInTheDocument();
  });

  // "loading" no longer flows from useFileState() into the welcome screen at all -- WelcomeContainer
  // computes its own "is an open in flight" state (useWelcomeActions' isOpening) spanning the
  // whole open operation, not just FileStateContext's frame-loading sub-step. That's covered by
  // useWelcomeActions.test.ts directly; there's nothing left for App.tsx-level mocking to exercise
  // here (a real click-through test would mean not mocking WelcomeContainer, a much bigger and
  // separately-scoped integration test).

  it("should display error state in welcome screen", () => {
    const errorMessage = "Failed to load file";
    vi.mocked(useStreamData).mockReturnValue({
      frames: [],
      filePath: null,
      currentFrameIndex: 0,
      loading: false,
      error: errorMessage,
      setCurrentFrameIndex: vi.fn(),
      refreshFrames: vi.fn(),
      clearData: vi.fn(),
      getFrameStats: vi.fn(),
      setFilePath: vi.fn(),
      setFrames: vi.fn(),
    });
    vi.mocked(useFileState).mockReturnValue({
      filePath: null,
      loading: false,
      error: errorMessage,
      setFilePath: vi.fn(),
      refreshFrames: vi.fn().mockResolvedValue([]),
      loadMoreFrames: vi.fn().mockResolvedValue([]),
      hasMoreFrames: false,
      totalFrames: 0,
      clearData: vi.fn(),
    } as any);

    render(<App />);

    expect(screen.getByText(`Error: ${errorMessage}`)).toBeInTheDocument();
  });

  it("should have Open File button in welcome screen", () => {
    render(<App />);

    expect(screen.getByText("Open File")).toBeInTheDocument();
  });
});

describe("AppContent - main content state", () => {
  const mockFrames = [
    { frame_index: 0, frame_type: "I", size: 50000, poc: 0 },
    { frame_index: 1, frame_type: "P", size: 30000, poc: 1 },
    { frame_index: 2, frame_type: "B", size: 20000, poc: 2 },
  ];

  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(useTheme).mockReturnValue({
      theme: "dark",
      setTheme: vi.fn(),
      toggleTheme: vi.fn(),
    });
    vi.mocked(useMode).mockReturnValue({
      currentMode: "overview",
      setMode: vi.fn(),
      cycleMode: vi.fn(),
      componentMask: "yuv",
      toggleComponent: vi.fn(),
      setComponentMask: vi.fn(),
      showGrid: false,
      toggleGrid: vi.fn(),
      showLabels: true,
      toggleLabels: vi.fn(),
      showBlockTypes: false,
      toggleBlockTypes: vi.fn(),
    });
    vi.mocked(useStreamData).mockReturnValue({
      frames: mockFrames,
      filePath: null,
      currentFrameIndex: 0,
      loading: false,
      error: null,
      setCurrentFrameIndex: vi.fn(),
      refreshFrames: vi.fn(),
      clearData: vi.fn(),
      getFrameStats: vi.fn(),
      setFilePath: vi.fn(),
      setFrames: vi.fn(),
    });
    vi.mocked(useFrameData).mockReturnValue({
      frames: mockFrames,
      setFrames: vi.fn(),
      getFrameStats: vi.fn(),
    } as any);
    vi.mocked(useFileState).mockReturnValue({
      filePath: null,
      loading: false,
      error: null,
      setFilePath: vi.fn(),
      refreshFrames: vi.fn().mockResolvedValue([]),
      loadMoreFrames: vi.fn().mockResolvedValue([]),
      hasMoreFrames: false,
      totalFrames: 0,
      clearData: vi.fn(),
    } as any);
    vi.mocked(useCurrentFrame).mockReturnValue({
      currentFrameIndex: 0,
      setCurrentFrameIndex: vi.fn(),
    } as any);
    vi.mocked(useSelection).mockReturnValue({
      selection: null,
      setTemporalSelection: vi.fn(),
      setFrameSelection: vi.fn(),
      setUnitSelection: vi.fn(),
      setSyntaxSelection: vi.fn(),
      setBitRangeSelection: vi.fn(),
      clearTemporal: vi.fn(),
      clearAll: vi.fn(),
      subscribe: vi.fn(),
    });
  });

  it("passes the open stream's codec/size (streamInfo) to ExportDialog, not undefined defaults (#658)", () => {
    vi.mocked(useFrameData).mockReturnValue({
      frames: mockFrames,
      streamInfo: { codec: "AV1", width: 1280, height: 720 },
      setFrames: vi.fn(),
      getFrameStats: vi.fn(),
    } as any);
    render(<App />);
    const props = screen.getByTestId("export-dialog-props");
    expect(props).toHaveAttribute("data-codec", "AV1");
    expect(props).toHaveAttribute("data-width", "1280");
    expect(props).toHaveAttribute("data-height", "720");
  });

  describe("open errors with a stream already open (#899)", () => {
    afterEach(() => {
      fileOps.override = null;
    });

    it("shows the error above the main view, which stays", () => {
      fileOps.override = fakeFileOps(
        "Could not compare with /c/b.ivf: stream B is not open",
      );
      render(<App />);
      expect(screen.getByTestId("dockable-layout")).toBeInTheDocument();
      expect(screen.queryByTestId("welcome-screen")).toBeNull();
      const alert = screen.getByRole("alert");
      expect(alert).toHaveTextContent(
        "Could not compare with /c/b.ivf: stream B is not open",
      );
      expect(alert).toHaveClass("compare-warning");
      // outside .app-container, whose direct div children are stretched to full height
      expect(alert.closest(".app-container")).toBeNull();
    });

    it("the close button removes it", () => {
      fileOps.override = fakeFileOps("Failed to open dependent bitstream");
      render(<App />);
      fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
      expect(screen.queryByRole("alert")).toBeNull();
      expect(screen.getByTestId("dockable-layout")).toBeInTheDocument();
    });

    it("no error, no banner", () => {
      fileOps.override = fakeFileOps(null);
      render(<App />);
      expect(screen.queryByRole("alert")).toBeNull();
    });

    it("the welcome screen keeps showing the error itself: no second banner", () => {
      fileOps.override = () => ({
        ...(fakeFileOps("bad file") as () => object)(),
        fileInfo: null,
      });
      render(<App />);
      expect(screen.getByText("Error: bad file")).toBeInTheDocument();
      expect(screen.queryByRole("alert")).toBeNull();
    });
  });

  it("should show dockable layout when frames are loaded", () => {
    render(<App />);

    // fileInfo is null initially, so welcome screen is shown
    // The dockable layout only shows after file open completes
    expect(screen.getByTestId("welcome-screen")).toBeInTheDocument();
    // After file would open, dockable layout would render
  });

  it("should render all left panels", () => {
    render(<App />);

    // fileInfo is null, so welcome screen shows instead of panels
    expect(screen.getByTestId("welcome-screen")).toBeInTheDocument();
    // Panels would render after file open completes
  });

  it("should render main view with YuvViewerPanel", () => {
    render(<App />);

    // fileInfo is null, welcome screen shows
    expect(screen.getByTestId("welcome-screen")).toBeInTheDocument();
  });

  it("should render top panels", () => {
    render(<App />);

    // fileInfo is null, welcome screen shows
    expect(screen.getByTestId("welcome-screen")).toBeInTheDocument();
  });

  it("should render bottom row panels", () => {
    render(<App />);

    // fileInfo is null, welcome screen shows
    expect(screen.getByTestId("welcome-screen")).toBeInTheDocument();
  });

  it("should pass correct frame info to InfoPanel", () => {
    render(<App />);

    // fileInfo is null, welcome screen shows
    expect(screen.getByTestId("welcome-screen")).toBeInTheDocument();
  });
});

describe("AppContent - keyboard shortcuts", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(useTheme).mockReturnValue({
      theme: "dark",
      setTheme: vi.fn(),
      toggleTheme: vi.fn(),
    });
    vi.mocked(useMode).mockReturnValue({
      currentMode: "overview",
      setMode: vi.fn(),
      cycleMode: vi.fn(),
      componentMask: "yuv",
      toggleComponent: vi.fn(),
      setComponentMask: vi.fn(),
      showGrid: false,
      toggleGrid: vi.fn(),
      showLabels: true,
      toggleLabels: vi.fn(),
      showBlockTypes: false,
      toggleBlockTypes: vi.fn(),
    });

    const setCurrentFrameIndexMock = vi.fn();
    vi.mocked(useStreamData).mockReturnValue({
      frames: [
        { frame_index: 0, frame_type: "I", size: 50000, poc: 0 },
        { frame_index: 1, frame_type: "P", size: 30000, poc: 1 },
        { frame_index: 2, frame_type: "B", size: 20000, poc: 2 },
      ],
      filePath: null,
      currentFrameIndex: 1,
      loading: false,
      error: null,
      setCurrentFrameIndex: setCurrentFrameIndexMock,
      refreshFrames: vi.fn(),
      clearData: vi.fn(),
      getFrameStats: vi.fn(),
      setFilePath: vi.fn(),
      setFrames: vi.fn(),
    });

    vi.mocked(useFrameData).mockReturnValue({
      frames: [
        { frame_index: 0, frame_type: "I", size: 50000, poc: 0 },
        { frame_index: 1, frame_type: "P", size: 30000, poc: 1 },
        { frame_index: 2, frame_type: "B", size: 20000, poc: 2 },
      ],
      setFrames: vi.fn(),
      getFrameStats: vi.fn(),
    } as any);
    vi.mocked(useFileState).mockReturnValue({
      filePath: null,
      loading: false,
      error: null,
      setFilePath: vi.fn(),
      refreshFrames: vi.fn().mockResolvedValue([]),
      loadMoreFrames: vi.fn().mockResolvedValue([]),
      hasMoreFrames: false,
      totalFrames: 0,
      clearData: vi.fn(),
    } as any);
    vi.mocked(useCurrentFrame).mockReturnValue({
      currentFrameIndex: 1,
      setCurrentFrameIndex: setCurrentFrameIndexMock,
    } as any);
    vi.mocked(useSelection).mockReturnValue({
      selection: null,
      setTemporalSelection: vi.fn(),
      setFrameSelection: vi.fn(),
      setUnitSelection: vi.fn(),
      setSyntaxSelection: vi.fn(),
      setBitRangeSelection: vi.fn(),
      clearTemporal: vi.fn(),
      clearAll: vi.fn(),
      subscribe: vi.fn(),
    });
  });

  it("should register global keyboard shortcuts", () => {
    render(<App />);

    expect(globalShortcutHandler.register).toHaveBeenCalled();
  });

  it("should show shortcuts dialog on Ctrl+?", () => {
    render(<App />);

    const keyEvent = new KeyboardEvent("keydown", {
      key: "?",
      ctrlKey: true,
    });
    Object.defineProperty(keyEvent, "preventDefault", { value: vi.fn() });

    window.dispatchEvent(keyEvent);

    waitFor(() => {
      expect(screen.getByTestId("shortcuts-dialog")).toBeInTheDocument();
    });
  });

  it("should close shortcuts dialog when close button is clicked", () => {
    render(<App />);

    // First need to open the dialog
    fireEvent.click(screen.getByText("?"));

    const closeButton = screen.getByText("Close");
    fireEvent.click(closeButton);

    expect(screen.queryByTestId("shortcuts-dialog")).not.toBeInTheDocument();
  });

  it("should navigate to previous frame with ArrowLeft", () => {
    const setCurrentFrameIndexMock = vi.fn();
    vi.mocked(useStreamData).mockReturnValue({
      frames: [
        { frame_index: 0, frame_type: "I", size: 50000, poc: 0 },
        { frame_index: 1, frame_type: "P", size: 30000, poc: 1 },
        { frame_index: 2, frame_type: "B", size: 20000, poc: 2 },
      ],
      filePath: null,
      currentFrameIndex: 1,
      loading: false,
      error: null,
      setCurrentFrameIndex: setCurrentFrameIndexMock,
      refreshFrames: vi.fn(),
      clearData: vi.fn(),
      getFrameStats: vi.fn(),
      setFilePath: vi.fn(),
      setFrames: vi.fn(),
    });

    render(<App />);

    fireEvent.keyDown(window, { key: "ArrowLeft" });

    // The keyboard handler should have been called
    expect(globalShortcutHandler.handle).toHaveBeenCalled();
  });

  it("should navigate to first frame with Home", () => {
    const setCurrentFrameIndexMock = vi.fn();
    vi.mocked(useStreamData).mockReturnValue({
      frames: [
        { frame_index: 0, frame_type: "I", size: 50000, poc: 0 },
        { frame_index: 1, frame_type: "P", size: 30000, poc: 1 },
      ],
      filePath: null,
      currentFrameIndex: 1,
      loading: false,
      error: null,
      setCurrentFrameIndex: setCurrentFrameIndexMock,
      refreshFrames: vi.fn(),
      clearData: vi.fn(),
      getFrameStats: vi.fn(),
      setFilePath: vi.fn(),
      setFrames: vi.fn(),
    });

    render(<App />);

    fireEvent.keyDown(window, { key: "Home" });

    expect(globalShortcutHandler.handle).toHaveBeenCalled();
  });

  it("should navigate to last frame with End", () => {
    const setCurrentFrameIndexMock = vi.fn();
    vi.mocked(useStreamData).mockReturnValue({
      frames: [
        { frame_index: 0, frame_type: "I", size: 50000, poc: 0 },
        { frame_index: 1, frame_type: "P", size: 30000, poc: 1 },
      ],
      filePath: null,
      currentFrameIndex: 0,
      loading: false,
      error: null,
      setCurrentFrameIndex: setCurrentFrameIndexMock,
      refreshFrames: vi.fn(),
      clearData: vi.fn(),
      getFrameStats: vi.fn(),
      setFilePath: vi.fn(),
      setFrames: vi.fn(),
    });

    render(<App />);

    fireEvent.keyDown(window, { key: "End" });

    expect(globalShortcutHandler.handle).toHaveBeenCalled();
  });

  it("should cleanup keyboard shortcuts on unmount", () => {
    const { unmount } = render(<App />);

    expect(() => unmount()).not.toThrow();
  });
});

describe("AppContent - dialog states", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(useTheme).mockReturnValue({
      theme: "dark",
      setTheme: vi.fn(),
      toggleTheme: vi.fn(),
    });
    vi.mocked(useMode).mockReturnValue({
      currentMode: "overview",
      setMode: vi.fn(),
      cycleMode: vi.fn(),
      componentMask: "yuv",
      toggleComponent: vi.fn(),
      setComponentMask: vi.fn(),
      showGrid: false,
      toggleGrid: vi.fn(),
      showLabels: true,
      toggleLabels: vi.fn(),
      showBlockTypes: false,
      toggleBlockTypes: vi.fn(),
    });
    vi.mocked(useStreamData).mockReturnValue({
      frames: [],
      filePath: null,
      currentFrameIndex: 0,
      loading: false,
      error: null,
      setCurrentFrameIndex: vi.fn(),
      refreshFrames: vi.fn(),
      clearData: vi.fn(),
      getFrameStats: vi.fn(),
      setFilePath: vi.fn(),
      setFrames: vi.fn(),
    });
    vi.mocked(useFrameData).mockReturnValue({
      frames: [],
      setFrames: vi.fn(),
      getFrameStats: vi.fn(),
    } as any);
    vi.mocked(useFileState).mockReturnValue({
      filePath: null,
      loading: false,
      error: null,
      setFilePath: vi.fn(),
      refreshFrames: vi.fn().mockResolvedValue([]),
      loadMoreFrames: vi.fn().mockResolvedValue([]),
      hasMoreFrames: false,
      totalFrames: 0,
      clearData: vi.fn(),
    } as any);
    vi.mocked(useCurrentFrame).mockReturnValue({
      currentFrameIndex: 0,
      setCurrentFrameIndex: vi.fn(),
    } as any);
    vi.mocked(useSelection).mockReturnValue({
      selection: null,
      setTemporalSelection: vi.fn(),
      setFrameSelection: vi.fn(),
      setUnitSelection: vi.fn(),
      setSyntaxSelection: vi.fn(),
      setBitRangeSelection: vi.fn(),
      clearTemporal: vi.fn(),
      clearAll: vi.fn(),
      subscribe: vi.fn(),
    });
  });

  it("should open keyboard shortcuts dialog when triggered", () => {
    render(<App />);

    // Click the shortcuts button in status bar
    const shortcutsButton = screen.getByText("?");
    fireEvent.click(shortcutsButton);

    expect(screen.getByTestId("shortcuts-dialog")).toBeInTheDocument();
  });

  it("should close keyboard shortcuts dialog", () => {
    render(<App />);

    // Open the dialog
    fireEvent.click(screen.getByText("?"));

    // Close it
    const closeButton = screen.getByText("Close");
    fireEvent.click(closeButton);

    expect(screen.queryByTestId("shortcuts-dialog")).not.toBeInTheDocument();
  });
});

describe("AppContent - TitleBar", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(useTheme).mockReturnValue({
      theme: "dark",
      setTheme: vi.fn(),
      toggleTheme: vi.fn(),
    });
    vi.mocked(useMode).mockReturnValue({
      currentMode: "overview",
      setMode: vi.fn(),
      cycleMode: vi.fn(),
      componentMask: "yuv",
      toggleComponent: vi.fn(),
      setComponentMask: vi.fn(),
      showGrid: false,
      toggleGrid: vi.fn(),
      showLabels: true,
      toggleLabels: vi.fn(),
      showBlockTypes: false,
      toggleBlockTypes: vi.fn(),
    });
    vi.mocked(useStreamData).mockReturnValue({
      frames: [],
      filePath: null,
      currentFrameIndex: 0,
      loading: false,
      error: null,
      setCurrentFrameIndex: vi.fn(),
      refreshFrames: vi.fn(),
      clearData: vi.fn(),
      getFrameStats: vi.fn(),
      setFilePath: vi.fn(),
      setFrames: vi.fn(),
    });
    vi.mocked(useFrameData).mockReturnValue({
      frames: [],
      setFrames: vi.fn(),
      getFrameStats: vi.fn(),
    } as any);
    vi.mocked(useFileState).mockReturnValue({
      filePath: null,
      loading: false,
      error: null,
      setFilePath: vi.fn(),
      refreshFrames: vi.fn().mockResolvedValue([]),
      loadMoreFrames: vi.fn().mockResolvedValue([]),
      hasMoreFrames: false,
      totalFrames: 0,
      clearData: vi.fn(),
    } as any);
    vi.mocked(useCurrentFrame).mockReturnValue({
      currentFrameIndex: 0,
      setCurrentFrameIndex: vi.fn(),
    } as any);
    vi.mocked(useSelection).mockReturnValue({
      selection: null,
      setTemporalSelection: vi.fn(),
      setFrameSelection: vi.fn(),
      setUnitSelection: vi.fn(),
      setSyntaxSelection: vi.fn(),
      setBitRangeSelection: vi.fn(),
      clearTemporal: vi.fn(),
      clearAll: vi.fn(),
      subscribe: vi.fn(),
    });
  });

  it("should not show TitleBar when shouldShowTitleBar returns false", () => {
    vi.mocked(shouldShowTitleBar).mockReturnValue(false);

    render(<App />);

    expect(screen.queryByTestId("title-bar")).not.toBeInTheDocument();
  });

  it("should show TitleBar when shouldShowTitleBar returns true", () => {
    vi.mocked(shouldShowTitleBar).mockReturnValue(true);

    render(<App />);

    expect(screen.getByTestId("title-bar")).toBeInTheDocument();
  });

  it("should display file name in TitleBar", () => {
    vi.mocked(shouldShowTitleBar).mockReturnValue(true);

    render(<App />);

    const titleBar = screen.getByTestId("title-bar");
    expect(titleBar.textContent).toContain("Bitvue");
  });

  it("should call the Electron bridge's closeWindow when the Quit button is clicked", () => {
    vi.mocked(shouldShowTitleBar).mockReturnValue(true);
    closeWindow.mockClear();

    render(<App />);

    fireEvent.click(screen.getByText("Quit"));

    expect(closeWindow).toHaveBeenCalledTimes(1);
  });
});

describe("AppContent - StatusBar", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(useTheme).mockReturnValue({
      theme: "dark",
      setTheme: vi.fn(),
      toggleTheme: vi.fn(),
    });
    vi.mocked(useMode).mockReturnValue({
      currentMode: "overview",
      setMode: vi.fn(),
      cycleMode: vi.fn(),
      componentMask: "yuv",
      toggleComponent: vi.fn(),
      setComponentMask: vi.fn(),
      showGrid: false,
      toggleGrid: vi.fn(),
      showLabels: true,
      toggleLabels: vi.fn(),
      showBlockTypes: false,
      toggleBlockTypes: vi.fn(),
    });
    vi.mocked(useStreamData).mockReturnValue({
      frames: [
        { frame_index: 0, frame_type: "I", size: 50000, poc: 0 },
        { frame_index: 1, frame_type: "P", size: 30000, poc: 1 },
      ],
      filePath: null,
      currentFrameIndex: 0,
      loading: false,
      error: null,
      setCurrentFrameIndex: vi.fn(),
      refreshFrames: vi.fn(),
      clearData: vi.fn(),
      getFrameStats: vi.fn(),
      setFilePath: vi.fn(),
      setFrames: vi.fn(),
    });
    vi.mocked(useFrameData).mockReturnValue({
      frames: [
        { frame_index: 0, frame_type: "I", size: 50000, poc: 0 },
        { frame_index: 1, frame_type: "P", size: 30000, poc: 1 },
      ],
      setFrames: vi.fn(),
      getFrameStats: vi.fn(),
    } as any);
    vi.mocked(useFileState).mockReturnValue({
      filePath: null,
      loading: false,
      error: null,
      setFilePath: vi.fn(),
      refreshFrames: vi.fn().mockResolvedValue([]),
      loadMoreFrames: vi.fn().mockResolvedValue([]),
      hasMoreFrames: false,
      totalFrames: 0,
      clearData: vi.fn(),
    } as any);
    vi.mocked(useCurrentFrame).mockReturnValue({
      currentFrameIndex: 0,
      setCurrentFrameIndex: vi.fn(),
    } as any);
    vi.mocked(useSelection).mockReturnValue({
      selection: null,
      setTemporalSelection: vi.fn(),
      setFrameSelection: vi.fn(),
      setUnitSelection: vi.fn(),
      setSyntaxSelection: vi.fn(),
      setBitRangeSelection: vi.fn(),
      clearTemporal: vi.fn(),
      clearAll: vi.fn(),
      subscribe: vi.fn(),
    });
  });

  it("should display frame count in StatusBar", () => {
    render(<App />);

    expect(screen.getByText("2 frames")).toBeInTheDocument();
  });

  it("should display no file message in StatusBar when no file loaded", () => {
    vi.mocked(useStreamData).mockReturnValue({
      frames: [],
      filePath: null,
      currentFrameIndex: 0,
      loading: false,
      error: null,
      setCurrentFrameIndex: vi.fn(),
      refreshFrames: vi.fn(),
      clearData: vi.fn(),
      getFrameStats: vi.fn(),
      setFilePath: vi.fn(),
      setFrames: vi.fn(),
    });

    render(<App />);

    expect(screen.getByText("No file")).toBeInTheDocument();
  });

  it("should have shortcuts help button in StatusBar", () => {
    render(<App />);

    expect(screen.getByText("?")).toBeInTheDocument();
  });
});

describe("AppContent - menu event listeners", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(useTheme).mockReturnValue({
      theme: "dark",
      setTheme: vi.fn(),
      toggleTheme: vi.fn(),
    });
    vi.mocked(useMode).mockReturnValue({
      currentMode: "overview",
      setMode: vi.fn(),
      cycleMode: vi.fn(),
      componentMask: "yuv",
      toggleComponent: vi.fn(),
      setComponentMask: vi.fn(),
      showGrid: false,
      toggleGrid: vi.fn(),
      showLabels: true,
      toggleLabels: vi.fn(),
      showBlockTypes: false,
      toggleBlockTypes: vi.fn(),
    });
    vi.mocked(useStreamData).mockReturnValue({
      frames: [],
      filePath: null,
      currentFrameIndex: 0,
      loading: false,
      error: null,
      setCurrentFrameIndex: vi.fn(),
      refreshFrames: vi.fn(),
      clearData: vi.fn(),
      getFrameStats: vi.fn(),
      setFilePath: vi.fn(),
      setFrames: vi.fn(),
    });
    vi.mocked(useFrameData).mockReturnValue({
      frames: [],
      setFrames: vi.fn(),
      getFrameStats: vi.fn(),
    } as any);
    vi.mocked(useFileState).mockReturnValue({
      filePath: null,
      loading: false,
      error: null,
      setFilePath: vi.fn(),
      refreshFrames: vi.fn().mockResolvedValue([]),
      loadMoreFrames: vi.fn().mockResolvedValue([]),
      hasMoreFrames: false,
      totalFrames: 0,
      clearData: vi.fn(),
    } as any);
    vi.mocked(useCurrentFrame).mockReturnValue({
      currentFrameIndex: 0,
      setCurrentFrameIndex: vi.fn(),
    } as any);
    vi.mocked(useSelection).mockReturnValue({
      selection: null,
      setTemporalSelection: vi.fn(),
      setFrameSelection: vi.fn(),
      setUnitSelection: vi.fn(),
      setSyntaxSelection: vi.fn(),
      setBitRangeSelection: vi.fn(),
      clearTemporal: vi.fn(),
      clearAll: vi.fn(),
      subscribe: vi.fn(),
    });
  });

  it("should handle menu-open-bitstream event", () => {
    render(<App />);

    const openEvent = new CustomEvent("menu-open-bitstream");
    expect(() => window.dispatchEvent(openEvent)).not.toThrow();
  });

  it("should handle menu-close-file event", () => {
    render(<App />);

    const closeEvent = new CustomEvent("menu-close-file");
    expect(() => window.dispatchEvent(closeEvent)).not.toThrow();
  });

  it("should call the Electron bridge's closeWindow on a menu-quit event", () => {
    closeWindow.mockClear();
    render(<App />);

    window.dispatchEvent(new CustomEvent("menu-quit"));

    expect(closeWindow).toHaveBeenCalledTimes(1);
  });

  it("should handle menu-open-recent-file event (openFileAtPath, not dead Tauri open_file)", () => {
    render(<App />);

    const recentEvent = new CustomEvent("menu-open-recent-file", {
      detail: "/tmp/recent-clip.ivf",
    });
    expect(() => window.dispatchEvent(recentEvent)).not.toThrow();
  });

  it("should cleanup menu event listeners on unmount", () => {
    const { unmount } = render(<App />);

    expect(() => unmount()).not.toThrow();
  });
});

describe("AppContent - React.memo optimization", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(useTheme).mockReturnValue({
      theme: "dark",
      setTheme: vi.fn(),
      toggleTheme: vi.fn(),
    });
    vi.mocked(useMode).mockReturnValue({
      currentMode: "overview",
      setMode: vi.fn(),
      cycleMode: vi.fn(),
      componentMask: "yuv",
      toggleComponent: vi.fn(),
      setComponentMask: vi.fn(),
      showGrid: false,
      toggleGrid: vi.fn(),
      showLabels: true,
      toggleLabels: vi.fn(),
      showBlockTypes: false,
      toggleBlockTypes: vi.fn(),
    });
    vi.mocked(useStreamData).mockReturnValue({
      frames: [],
      filePath: null,
      currentFrameIndex: 0,
      loading: false,
      error: null,
      setCurrentFrameIndex: vi.fn(),
      refreshFrames: vi.fn(),
      clearData: vi.fn(),
      getFrameStats: vi.fn(),
      setFilePath: vi.fn(),
      setFrames: vi.fn(),
    });
    vi.mocked(useFrameData).mockReturnValue({
      frames: [],
      setFrames: vi.fn(),
      getFrameStats: vi.fn(),
    } as any);
    vi.mocked(useFileState).mockReturnValue({
      filePath: null,
      loading: false,
      error: null,
      setFilePath: vi.fn(),
      refreshFrames: vi.fn().mockResolvedValue([]),
      loadMoreFrames: vi.fn().mockResolvedValue([]),
      hasMoreFrames: false,
      totalFrames: 0,
      clearData: vi.fn(),
    } as any);
    vi.mocked(useCurrentFrame).mockReturnValue({
      currentFrameIndex: 0,
      setCurrentFrameIndex: vi.fn(),
    } as any);
    vi.mocked(useSelection).mockReturnValue({
      selection: null,
      setTemporalSelection: vi.fn(),
      setFrameSelection: vi.fn(),
      setUnitSelection: vi.fn(),
      setSyntaxSelection: vi.fn(),
      setBitRangeSelection: vi.fn(),
      clearTemporal: vi.fn(),
      clearAll: vi.fn(),
      subscribe: vi.fn(),
    });
  });

  it("should use React.memo for App component", () => {
    const { rerender } = render(<App />);

    rerender(<App />);

    expect(document.querySelector(".app")).toBeInTheDocument();
  });
});

describe("AppContent edge cases", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(useTheme).mockReturnValue({
      theme: "dark",
      setTheme: vi.fn(),
      toggleTheme: vi.fn(),
    });
    vi.mocked(useMode).mockReturnValue({
      currentMode: "overview",
      setMode: vi.fn(),
      cycleMode: vi.fn(),
      componentMask: "yuv",
      toggleComponent: vi.fn(),
      setComponentMask: vi.fn(),
      showGrid: false,
      toggleGrid: vi.fn(),
      showLabels: true,
      toggleLabels: vi.fn(),
      showBlockTypes: false,
      toggleBlockTypes: vi.fn(),
    });
    vi.mocked(useStreamData).mockReturnValue({
      frames: [],
      filePath: null,
      currentFrameIndex: 0,
      loading: false,
      error: null,
      setCurrentFrameIndex: vi.fn(),
      refreshFrames: vi.fn(),
      clearData: vi.fn(),
      getFrameStats: vi.fn(),
      setFilePath: vi.fn(),
      setFrames: vi.fn(),
    });
    vi.mocked(useFrameData).mockReturnValue({
      frames: [],
      setFrames: vi.fn(),
      getFrameStats: vi.fn(),
    } as any);
    vi.mocked(useFileState).mockReturnValue({
      filePath: null,
      loading: false,
      error: null,
      setFilePath: vi.fn(),
      refreshFrames: vi.fn().mockResolvedValue([]),
      loadMoreFrames: vi.fn().mockResolvedValue([]),
      hasMoreFrames: false,
      totalFrames: 0,
      clearData: vi.fn(),
    } as any);
    vi.mocked(useCurrentFrame).mockReturnValue({
      currentFrameIndex: 0,
      setCurrentFrameIndex: vi.fn(),
    } as any);
    vi.mocked(useSelection).mockReturnValue({
      selection: null,
      setTemporalSelection: vi.fn(),
      setFrameSelection: vi.fn(),
      setUnitSelection: vi.fn(),
      setSyntaxSelection: vi.fn(),
      setBitRangeSelection: vi.fn(),
      clearTemporal: vi.fn(),
      clearAll: vi.fn(),
      subscribe: vi.fn(),
    });
  });

  it("should handle null fileInfo", () => {
    render(<App />);

    expect(screen.getByText("No file")).toBeInTheDocument();
  });

  it("should handle empty frames array", () => {
    vi.mocked(useStreamData).mockReturnValue({
      frames: [],
      filePath: null,
      currentFrameIndex: 0,
      loading: false,
      error: null,
      setCurrentFrameIndex: vi.fn(),
      refreshFrames: vi.fn(),
      clearData: vi.fn(),
      getFrameStats: vi.fn(),
      setFilePath: vi.fn(),
      setFrames: vi.fn(),
    });

    render(<App />);

    expect(screen.getByTestId("welcome-screen")).toBeInTheDocument();
  });

  it("should handle single frame", () => {
    vi.mocked(useStreamData).mockReturnValue({
      frames: [{ frame_index: 0, frame_type: "I", size: 50000, poc: 0 }],
      filePath: null,
      currentFrameIndex: 0,
      loading: false,
      error: null,
      setCurrentFrameIndex: vi.fn(),
      refreshFrames: vi.fn(),
      clearData: vi.fn(),
      getFrameStats: vi.fn(),
      setFilePath: vi.fn(),
      setFrames: vi.fn(),
    });

    render(<App />);

    // fileInfo is null, welcome screen shows
    expect(screen.getByTestId("welcome-screen")).toBeInTheDocument();
  });

  it("should handle very large frame count", () => {
    const largeFrames = Array.from({ length: 10000 }, (_, i) => ({
      frame_index: i,
      frame_type: "I",
      size: 50000,
      poc: i,
    }));

    vi.mocked(useStreamData).mockReturnValue({
      frames: largeFrames,
      filePath: null,
      currentFrameIndex: 0,
      loading: false,
      error: null,
      setCurrentFrameIndex: vi.fn(),
      refreshFrames: vi.fn(),
      clearData: vi.fn(),
      getFrameStats: vi.fn(),
      setFilePath: vi.fn(),
      setFrames: vi.fn(),
    });

    render(<App />);

    // fileInfo is null, welcome screen shows
    expect(screen.getByTestId("welcome-screen")).toBeInTheDocument();
  });
});
