/* eslint-disable @typescript-eslint/no-explicit-any */
/**
 * App.tsx wiring pinned before the #650 split: the dock layout's panel lists (ids, titles, icons,
 * order), what each panel wrapper passes to its panel, the compare / no-frames / welcome branches,
 * the App-level keyboard shortcuts (key-frame jumps, go-to-frame, reload, events) and the debug
 * YUV dialog flow. Panels and dialogs are mocked to record their props.
 */
import { describe, it, expect, vi, beforeEach } from "vitest";
import { act, fireEvent, render, screen } from "@testing-library/react";
import App from "@/App";
import { useMode } from "@/contexts/ModeContext";
import {
  useCurrentFrame,
  useFileState,
  useFrameData,
} from "@/contexts/StreamDataContext";
import { useCompare } from "@/contexts/CompareContext";
import { useYuvDiff } from "@/contexts/YuvDiffContext";
import { shouldShowTitleBar } from "@/utils/platform";

const seen = vi.hoisted(() => ({
  props: {} as Record<string, any>,
  dock: null as any,
}));

function rec(name: string) {
  return function Recorded(p: any) {
    seen.props[name] = p;
    return <div data-testid={name} />;
  };
}

vi.mock("@/contexts/ThemeContext", () => ({
  useTheme: () => ({ theme: "dark", setTheme: vi.fn() }),
}));
vi.mock("@/contexts/ModeContext", () => ({
  ModeProvider: ({ children }: any) => <>{children}</>,
  useMode: vi.fn(),
}));
vi.mock("@/contexts/StreamDataContext", () => ({
  FrameDataProvider: ({ children }: any) => <>{children}</>,
  FileStateProvider: ({ children }: any) => <>{children}</>,
  useFrameData: vi.fn(),
  useFileState: vi.fn(),
  useCurrentFrame: vi.fn(),
}));
vi.mock("@/contexts/SelectionContext", () => ({
  SelectionProvider: ({ children }: any) => <>{children}</>,
}));
vi.mock("@/contexts/CompareContext", () => ({
  CompareProvider: ({ children }: any) => <>{children}</>,
  useCompare: vi.fn(),
}));
vi.mock("@/contexts/YuvDiffContext", () => ({
  YuvDiffProvider: ({ children }: any) => <>{children}</>,
  useYuvDiff: vi.fn(),
}));
vi.mock("@/contexts/LayoutContext", () => ({
  useLayout: () => ({
    saveLayout: vi.fn(),
    loadLayout: vi.fn(),
    resetLayout: vi.fn(),
  }),
}));

const bridge = vi.hoisted(() => ({
  closeWindow: vi.fn(),
  setHasOpenFile: vi.fn(),
  showOpenDialog: vi.fn(),
}));
vi.mock("@/services/electronBridgeService", () => ({
  ...bridge,
  onSidecarRestarted: vi.fn(() => () => {}),
  frameInfoToGraphFrame: (f: any) => ({ graph: f.frame_index }),
}));

const fileOps = vi.hoisted(() => ({
  value: null as any,
}));
vi.mock("@/hooks/useAppFileOperations", () => ({
  useAppFileOperations: (cb: any) => {
    fileOps.value.cb = cb;
    return fileOps.value;
  },
}));
const exportEvidence = vi.hoisted(() => vi.fn());
vi.mock("@/hooks/useExportEvidenceBundle", () => ({
  useExportEvidenceBundle: () => exportEvidence,
}));

vi.mock("@/components/ErrorBoundary", () => ({
  ErrorBoundary: ({ children }: any) => <>{children}</>,
}));
vi.mock("@/components/PanelErrorBoundary", () => ({
  PanelErrorBoundary: ({ panelName, children }: any) => (
    <section data-panel-name={panelName}>{children}</section>
  ),
}));
vi.mock("@/components/WelcomeContainer", () => ({
  WelcomeContainer: (p: any) => rec("WelcomeContainer")(p),
}));
vi.mock("@/components/TitleBar", () => ({
  TitleBar: (p: any) => rec("TitleBar")(p),
}));
vi.mock("@/components/StatusBar", () => ({
  StatusBar: (p: any) => rec("StatusBar")(p),
}));
vi.mock("@/components/KeyboardShortcutsDialog", () => ({
  KeyboardShortcutsDialog: (p: any) => rec("KeyboardShortcutsDialog")(p),
}));
vi.mock("@/components/ErrorDialog", () => ({
  ErrorDialog: (p: any) => rec("ErrorDialog")(p),
}));
vi.mock("@/components/ExportDialog", () => ({
  ExportDialog: (p: any) => rec("ExportDialog")(p),
}));
vi.mock("@/components/panels/LoadDebugYuvDialog", () => ({
  LoadDebugYuvDialog: (p: any) => (
    <div data-testid="LoadDebugYuvDialog" data-path={p.filePath}>
      <button
        onClick={() =>
          p.onConfirm({ width: 64, height: 32, format: "420", bitdepth: 8 })
        }
      >
        confirm-yuv
      </button>
      <button onClick={p.onCancel}>cancel-yuv</button>
    </div>
  ),
}));
vi.mock("@/components/CompareWorkspace/CompareWorkspace", () => ({
  default: (p: any) => rec("CompareWorkspace")(p),
}));
vi.mock("@/components/panels", () => {
  const r = (name: string) =>
    function Recorded(p: any) {
      seen.props[name] = p;
      return <div data-testid={name} />;
    };
  return {
    DockableLayout: (p: any) => {
      seen.dock = p;
      const MainView = p.mainView;
      const all = [
        p.pinnedLeftPanel,
        ...p.leftPanels,
        ...p.topPanels,
        ...p.bottomRowPanels,
      ];
      return (
        <div data-testid="dock">
          <MainView />
          {all.map((panel: any) => {
            const C = panel.component;
            return <C key={panel.id} />;
          })}
        </div>
      );
    },
    YuvViewerPanel: r("YuvViewerPanel"),
    StreamTreePanel: r("StreamTreePanel"),
    SyntaxDetailPanel: r("SyntaxDetailPanel"),
    SelectionInfoPanel: r("SelectionInfoPanel"),
    UnitHexPanel: r("UnitHexPanel"),
    StatisticsPanel: r("StatisticsPanel"),
    BitrateGraphPanel: r("BitrateGraphPanel"),
    InfoPanel: r("InfoPanel"),
    DetailsPanel: r("DetailsPanel"),
    YuvDiffPanel: r("YuvDiffPanel"),
    DiagnosticsPanel: r("DiagnosticsPanel"),
    FilmstripPanel: r("FilmstripPanel"),
    bridgeDiagnosticToDiagnostic: (d: any) => ({ mapped: d.id }),
  };
});
vi.mock("@/utils/platform", () => ({
  shouldShowTitleBar: vi.fn(() => false),
  isMacOS: vi.fn(() => false),
}));
vi.mock("@/utils/logger", () => ({
  createLogger: () => ({
    debug: vi.fn(),
    info: vi.fn(),
    warn: vi.fn(),
    error: vi.fn(),
  }),
}));

const frames = [
  { frame_index: 0, frame_type: "I", key_frame: true, size: 10 },
  { frame_index: 1, frame_type: "P", size: 5 },
  { frame_index: 2, frame_type: "P", size: 5 },
  { frame_index: 3, frame_type: "I", key_frame: true, size: 9 },
  { frame_index: 4, frame_type: "P", size: 4 },
];
const streamInfo = { frameRate: 25, codec: "AV1", width: 64, height: 32 };
let setCurrentFrameIndex: ReturnType<typeof vi.fn>;
let current = 2;
const setMode = vi.fn();
const handleFKey = vi.fn(() => true);
const loadFile = vi.fn();
const setFrameB = vi.fn();

function setup({
  frameList = frames as any[],
  success = true,
  workspace = null as any,
  openError = null as string | null,
} = {}) {
  setCurrentFrameIndex = vi.fn();
  vi.mocked(useFrameData).mockReturnValue({
    frames: frameList,
    streamInfo,
  } as any);
  vi.mocked(useFileState).mockReturnValue({
    filePath: "/c/a.ivf",
    error: null,
    diagnostics: [{ id: "d1" }, { id: "d2" }],
  } as any);
  vi.mocked(useCurrentFrame).mockReturnValue({
    currentFrameIndex: current,
    setCurrentFrameIndex,
  } as any);
  vi.mocked(useCompare).mockReturnValue({
    workspace,
    framesB: [{ frame_index: 7 }],
    currentFrameB: 7,
    setFrameB,
  } as any);
  vi.mocked(useYuvDiff).mockReturnValue({ loadFile } as any);
  vi.mocked(useMode).mockReturnValue({
    setMode,
    setActiveCodec: vi.fn(),
    handleFKey,
    toggleOverlay: vi.fn(),
    clearOverlays: vi.fn(),
    availableOverlays: [],
  } as any);
  fileOps.value = {
    fileInfo: success ? { success: true, path: "/c/a.ivf" } : null,
    openError,
    setOpenError: vi.fn(),
    handleOpenFile: vi.fn(),
    openFileAtPath: vi.fn(),
    handleCloseFile: vi.fn(),
    handleOpenDependentFile: vi.fn(),
  };
}

const key = (k: string, init: KeyboardEventInit = {}) =>
  act(() => {
    document.body.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: k,
        cancelable: true,
        bubbles: true,
        ...init,
      }),
    );
  });

beforeEach(() => {
  vi.clearAllMocks();
  seen.props = {};
  seen.dock = null;
  current = 2;
  vi.mocked(shouldShowTitleBar).mockReturnValue(false);
});

describe("App dock layout (#650)", () => {
  it("panel lists: ids, titles, icons, order", () => {
    setup();
    render(<App />);
    const pick = (p: any) => [p.id, p.title, p.icon];
    expect({
      pinned: pick(seen.dock.pinnedLeftPanel),
      left: seen.dock.leftPanels.map(pick),
      top: seen.dock.topPanels.map(pick),
      bottom: seen.dock.bottomRowPanels.map(pick),
    }).toEqual({
      pinned: ["stream", "Stream", "symbol-tree"],
      left: [
        ["syntax", "Syntax", "code"],
        ["selection", "Selection", "info"],
        ["hex", "Unit HEX", "file-code"],
        ["yuv-diff", "YUV Diff", "diff"],
      ],
      top: [["filmstrip", "Filmstrip", "media"]],
      bottom: [
        ["info", "Info", "info"],
        ["details", "Details", "list-tree"],
        ["stats", "Stats", "graph"],
        ["bitrate", "Bitrate", "pulse"],
        ["diagnostics", "Diagnostics", "warning"],
      ],
    });
  });

  it("panel lists and components keep their identity across renders", () => {
    setup();
    render(<App />);
    const first = seen.dock;
    key("?"); // AppContent state change: renders the layout again
    expect(seen.dock).not.toBe(first);
    for (const k of [
      "pinnedLeftPanel",
      "leftPanels",
      "topPanels",
      "bottomRowPanels",
      "mainView",
    ]) {
      expect(seen.dock[k], k).toBe(first[k]);
    }
  });

  it("each panel sits in its own error boundary, in order", () => {
    setup();
    const { container } = render(<App />);
    expect(
      Array.from(container.querySelectorAll("[data-panel-name]")).map((e) =>
        e.getAttribute("data-panel-name"),
      ),
    ).toEqual([
      "Player",
      "Stream",
      "Syntax",
      "Selection",
      "Unit HEX",
      "YUV Diff",
      "Filmstrip",
      "Info",
      "Details",
      "Stats",
      "Bitrate",
      "Diagnostics",
    ]);
  });

  it("panel wrappers pass context data to their panels", () => {
    setup();
    render(<App />);
    const p = seen.props;
    expect(p.YuvViewerPanel).toEqual({
      currentFrameIndex: 2,
      totalFrames: 5,
      onFrameChange: setCurrentFrameIndex,
    });
    expect(p.FilmstripPanel).toEqual({ frames });
    expect(p.InfoPanel).toEqual({
      filePath: "/c/a.ivf",
      frameCount: 5,
      currentFrameIndex: 2,
      currentFrame: frames[2],
    });
    expect(p.DetailsPanel).toEqual({ frame: frames[2] });
    expect(p.StatisticsPanel).toEqual({ frameRate: 25 });
    expect(p.BitrateGraphPanel).toEqual({
      frames: [0, 1, 2, 3, 4].map((graph) => ({ graph })),
      frameRate: 25,
    });
    expect(p.DiagnosticsPanel).toEqual({
      diagnostics: [{ mapped: "d1" }, { mapped: "d2" }],
    });
    expect(p.YuvDiffPanel).toEqual({
      currentFrameIndex: 2,
      onJumpToFrame: setCurrentFrameIndex,
    });
    for (const n of [
      "StreamTreePanel",
      "SyntaxDetailPanel",
      "SelectionInfoPanel",
      "UnitHexPanel",
    ]) {
      expect(p[n], n).toEqual({});
    }
  });

  it("a current index past the end gives null frames, no file path gives undefined", () => {
    current = 9;
    setup();
    vi.mocked(useFileState).mockReturnValue({
      filePath: null,
      error: null,
      diagnostics: [],
    } as any);
    vi.mocked(useFrameData).mockReturnValue({
      frames,
      streamInfo: { frameRate: null },
    } as any);
    render(<App />);
    expect(seen.props.InfoPanel.currentFrame).toBeNull();
    expect(seen.props.InfoPanel.filePath).toBeUndefined();
    expect(seen.props.DetailsPanel.frame).toBeNull();
    expect(seen.props.StatisticsPanel.frameRate).toBeUndefined();
  });
});

describe("App main-area branches (#650)", () => {
  it("compare workspace replaces the dock, A follows the main frame", () => {
    setup({ workspace: { id: 1 } });
    render(<App />);
    expect(screen.queryByTestId("dock")).toBeNull();
    expect(seen.props.CompareWorkspace).toEqual({
      framesA: frames,
      framesB: [{ frame_index: 7 }],
      currentFrameA: 2,
      currentFrameB: 7,
      onFrameChangeA: setCurrentFrameIndex,
      onFrameChangeB: setFrameB,
    });
  });

  it("a file with no frames shows the no-frames message; its button opens a file", () => {
    setup({ frameList: [] });
    render(<App />);
    expect(screen.getByText("No Frames Available")).toBeInTheDocument();
    expect(
      screen.getByText("The file was opened but no frames could be loaded."),
    ).toBeInTheDocument();
    fireEvent.click(screen.getByText("Open Different File"));
    expect(fileOps.value.handleOpenFile).toHaveBeenCalled();
    expect(bridge.setHasOpenFile).toHaveBeenLastCalledWith(false);
  });

  it("no file: welcome screen with the open callbacks and the error", () => {
    setup({ success: false, openError: "bad file" });
    render(<App />);
    const w = seen.props.WelcomeContainer;
    expect(w.onOpenFile).toBe(fileOps.value.handleOpenFile);
    expect(w.openFileAtPath).toBe(fileOps.value.openFileAtPath);
    expect(w.error).toBe("bad file");
    act(() => w.onShowShortcuts());
    expect(seen.props.KeyboardShortcutsDialog.isOpen).toBe(true);
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("an open file reports itself to the main process", () => {
    setup();
    render(<App />);
    expect(bridge.setHasOpenFile).toHaveBeenLastCalledWith(true);
  });

  it("status bar, export dialog and title bar props", () => {
    vi.mocked(shouldShowTitleBar).mockReturnValue(true);
    setup();
    render(<App />);
    expect(seen.props.StatusBar.fileInfo).toBe(fileOps.value.fileInfo);
    expect(seen.props.StatusBar.frameCount).toBe(5);
    expect(seen.props.ExportDialog).toMatchObject({
      isOpen: false,
      frames,
      codec: "AV1",
      width: 64,
      height: 32,
    });
    const t = seen.props.TitleBar;
    expect(t.fileName).toBe("/c/a.ivf");
    expect(t.onOpenFile).toBe(fileOps.value.handleOpenFile);
    expect(t.onOpenDependentFile).toBe(fileOps.value.handleOpenDependentFile);
    expect(t.onCloseFile).toBe(fileOps.value.handleCloseFile);
    expect(t.onModeChange).toBe(setMode);
    act(() => t.onQuit());
    expect(bridge.closeWindow).toHaveBeenCalled();
    act(() => t.onShowShortcuts());
    expect(seen.props.KeyboardShortcutsDialog.isOpen).toBe(true);
    act(() => seen.props.KeyboardShortcutsDialog.onClose());
    expect(seen.props.KeyboardShortcutsDialog.isOpen).toBe(false);
  });

  it("the file-ops hook gets the error dialog, codec and recent-file callbacks", () => {
    setup();
    render(<App />);
    const cb = fileOps.value.cb;
    expect(cb.onCodecChange).toBe(
      vi.mocked(useMode).mock.results[0].value.setActiveCodec,
    );
    act(() => cb.onError("T", "M"));
    expect(seen.props.ErrorDialog).toMatchObject({
      isOpen: true,
      title: "T",
      message: "M",
    });
    act(() => seen.props.ErrorDialog.onClose());
    expect(seen.props.ErrorDialog.isOpen).toBe(false);
    expect(typeof cb.onFileOpened).toBe("function");
  });
});

describe("App keyboard shortcuts (#650)", () => {
  it("] / [ jump to the next / previous key frame", () => {
    setup();
    render(<App />);
    key("]");
    expect(setCurrentFrameIndex).toHaveBeenLastCalledWith(3);
    key("[");
    expect(setCurrentFrameIndex).toHaveBeenLastCalledWith(0);
  });

  it("no key frame in that direction: no jump", () => {
    current = 4;
    setup();
    render(<App />);
    key("]");
    expect(setCurrentFrameIndex).not.toHaveBeenCalled();
  });

  it("Ctrl+Arrow jumps between key frames too; plain arrows step one", () => {
    setup();
    render(<App />);
    key("ArrowRight", { ctrlKey: true });
    expect(setCurrentFrameIndex).toHaveBeenLastCalledWith(3);
    key("ArrowLeft", { ctrlKey: true });
    expect(setCurrentFrameIndex).toHaveBeenLastCalledWith(0);
    key("ArrowRight");
    expect(setCurrentFrameIndex).toHaveBeenLastCalledWith(3);
    key("ArrowLeft");
    expect(setCurrentFrameIndex).toHaveBeenLastCalledWith(1);
    key("End");
    expect(setCurrentFrameIndex).toHaveBeenLastCalledWith(4);
    key("Home");
    expect(setCurrentFrameIndex).toHaveBeenLastCalledWith(0);
  });

  it("after the frame changes, arrows step from the new frame", () => {
    setup();
    render(<App />);
    current = 4;
    vi.mocked(useCurrentFrame).mockReturnValue({
      currentFrameIndex: 4,
      setCurrentFrameIndex,
    } as any);
    key("?"); // re-render AppContent with the new frame
    key("ArrowLeft");
    expect(setCurrentFrameIndex).toHaveBeenLastCalledWith(3);
    key("[");
    expect(setCurrentFrameIndex).toHaveBeenLastCalledWith(3);
  });

  it("Ctrl+G opens Go To Frame; it jumps to the typed frame", () => {
    setup();
    render(<App />);
    key("g", { ctrlKey: true });
    const input = screen.getByRole("spinbutton");
    fireEvent.change(input, { target: { value: "4" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(setCurrentFrameIndex).toHaveBeenLastCalledWith(4);
  });

  it("Ctrl+R reloads the open file; Ctrl+O / Ctrl+W open / close", () => {
    setup();
    render(<App />);
    key("r", { ctrlKey: true });
    expect(fileOps.value.openFileAtPath).toHaveBeenCalledWith("/c/a.ivf");
    key("o", { ctrlKey: true });
    expect(fileOps.value.handleOpenFile).toHaveBeenCalled();
    key("w", { ctrlKey: true });
    expect(fileOps.value.handleCloseFile).toHaveBeenCalled();
  });

  it("Ctrl+E opens export, ? opens shortcuts, F-keys go to the mode", () => {
    setup();
    render(<App />);
    key("e", { ctrlKey: true });
    expect(seen.props.ExportDialog.isOpen).toBe(true);
    act(() => seen.props.ExportDialog.onClose());
    expect(seen.props.ExportDialog.isOpen).toBe(false);
    key("?");
    expect(seen.props.KeyboardShortcutsDialog.isOpen).toBe(true);
    key("F3");
    expect(handleFKey).toHaveBeenCalledWith(3);
  });

  it("Ctrl+S / Escape / Ctrl+Z / Ctrl+C dispatch their window events", () => {
    setup();
    render(<App />);
    const got: string[] = [];
    const names = [
      "save-current-frame",
      "clear-selection",
      "undo-selection",
      "copy-block-info",
    ];
    const on = (e: Event) => got.push(e.type);
    names.forEach((n) => window.addEventListener(n, on));
    key("s", { ctrlKey: true });
    key("Escape");
    key("z", { ctrlKey: true });
    key("c", { ctrlKey: true });
    names.forEach((n) => window.removeEventListener(n, on));
    expect(got).toEqual(names);
  });

  it("f toggles fullscreen; Escape leaves it instead of clearing the selection", () => {
    setup();
    render(<App />);
    const request = vi.fn(() => Promise.resolve());
    const exit = vi.fn(() => Promise.resolve());
    document.documentElement.requestFullscreen = request as any;
    document.exitFullscreen = exit as any;
    key("f");
    expect(request).toHaveBeenCalledTimes(1);
    Object.defineProperty(document, "fullscreenElement", {
      configurable: true,
      get: () => document.documentElement,
    });
    const cleared = vi.fn();
    window.addEventListener("clear-selection", cleared);
    key("Escape");
    key("f");
    window.removeEventListener("clear-selection", cleared);
    Object.defineProperty(document, "fullscreenElement", {
      configurable: true,
      get: () => null,
    });
    expect(exit).toHaveBeenCalledTimes(2);
    expect(cleared).not.toHaveBeenCalled();
  });
});

describe("App debug YUV flow (#650)", () => {
  it("menu pick -> confirm dialog -> loads with the chosen parameters", async () => {
    bridge.showOpenDialog.mockResolvedValue("/y/ref-64x32.yuv");
    setup();
    render(<App />);
    expect(screen.queryByTestId("LoadDebugYuvDialog")).toBeNull();
    await act(async () => {
      window.dispatchEvent(new CustomEvent("menu-open-debug-yuv"));
    });
    const dialog = await screen.findByTestId("LoadDebugYuvDialog");
    expect(dialog.getAttribute("data-path")).toBe("/y/ref-64x32.yuv");
    fireEvent.click(screen.getByText("confirm-yuv"));
    expect(loadFile).toHaveBeenCalledWith({
      path: "/y/ref-64x32.yuv",
      width: 64,
      height: 32,
      format: "420",
      bitdepth: 8,
    });
    expect(screen.queryByTestId("LoadDebugYuvDialog")).toBeNull();
  });

  it("cancel closes the dialog without loading", async () => {
    bridge.showOpenDialog.mockResolvedValue("/y/ref-64x32.yuv");
    setup();
    render(<App />);
    await act(async () => {
      window.dispatchEvent(new CustomEvent("menu-open-debug-yuv"));
    });
    fireEvent.click(await screen.findByText("cancel-yuv"));
    expect(loadFile).not.toHaveBeenCalled();
    expect(screen.queryByTestId("LoadDebugYuvDialog")).toBeNull();
  });

  it("open-error banner over an open stream; dismiss clears it", () => {
    setup({ openError: "B failed" });
    render(<App />);
    expect(screen.getByRole("alert").textContent).toContain("B failed");
    fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
    expect(fileOps.value.setOpenError).toHaveBeenCalledWith(null);
  });
});
