import { memo, useState } from "react";
import { closeWindow } from "./services/electronBridgeService";
import { useOpenFileStatus } from "./hooks/useOpenFileStatus";
import "./App.css";
import "./components/TimelineFilmstrip.css";
import { WelcomeContainer } from "./components/WelcomeContainer";
import { TitleBar } from "./components/TitleBar";
import { StatusBar } from "./components/StatusBar";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { SelectionProvider } from "./contexts/SelectionContext";
import { ModeProvider, useMode } from "./contexts/ModeContext";
import {
  FrameDataProvider,
  FileStateProvider,
  useFrameData,
  useCurrentFrame,
  useFileState,
} from "./contexts/StreamDataContext";
import { CompareProvider, useCompare } from "./contexts/CompareContext";
import { YuvDiffProvider, useYuvDiff } from "./contexts/YuvDiffContext";
import { useTheme } from "./contexts/ThemeContext";
import { useLayout } from "./contexts/LayoutContext";
import { isMacOS, shouldShowTitleBar } from "./utils/platform";
import { DockableLayout } from "./components/panels";
import {
  BOTTOM_ROW_PANELS,
  CompareWorkspaceFromContext,
  LEFT_PANELS,
  MainViewFromContext,
  STREAM_PANEL,
  TOP_PANELS,
} from "./components/AppPanels";
import { AppDialogs } from "./components/AppDialogs";

// Custom hooks for App logic
import { useAppFileOperations } from "./hooks/useAppFileOperations";
import { useAppShortcuts } from "./hooks/useAppShortcuts";
import { useAppDialogs } from "./hooks/useAppDialogs";
import { useRecentFiles } from "./hooks/useRecentFiles";
import { useExportEvidenceBundle } from "./hooks/useExportEvidenceBundle";
import { useFileMenuEvents } from "./hooks/useFileMenuEvents";
import { useLayoutMenuEvents } from "./hooks/useLayoutMenuEvents";
import { useOptionsMenuEvents } from "./hooks/useOptionsMenuEvents";
import { useOverlayMenuEvents } from "./hooks/useOverlayMenuEvents";
import { useModeMenuEvents } from "./hooks/useModeMenuEvents";
import { useThemeMenuEvents } from "./hooks/useThemeMenuEvents";
import { useSidecarLifecycleEvents } from "./hooks/useSidecarLifecycleEvents";

function App() {
  const { setTheme } = useTheme();

  // Theme changes (Options > Dark/Light Theme, mac native menu and Win/Linux TitleBar alike)
  useThemeMenuEvents(setTheme);
  return (
    <ModeProvider>
      <FrameDataProvider>
        <FileStateProvider>
          <SelectionProvider>
            <CompareProvider>
              <YuvDiffProvider>
                <AppContent />
              </YuvDiffProvider>
            </CompareProvider>
          </SelectionProvider>
        </FileStateProvider>
      </FrameDataProvider>
    </ModeProvider>
  );
}

/**
 * Main App Content component
 * Manages file operations, keyboard navigation, and UI state
 */
function AppContent() {
  const { frames, streamInfo } = useFrameData();
  const { error, filePath } = useFileState();
  const { currentFrameIndex, setCurrentFrameIndex } = useCurrentFrame();
  const { workspace: compareWorkspace } = useCompare();

  // GoToFrame dialog state
  const [showGoToFrame, setShowGoToFrame] = useState(false);

  // Layout context for save/load/reset
  const { saveLayout, loadLayout, resetLayout } = useLayout();

  // Recent files -- addRecentFile is called below whenever a file opens successfully;
  // recentFiles/removeRecentFile feed the welcome screen's Recent Files list.
  const { recentFiles, addRecentFile, removeRecentFile } = useRecentFiles();

  // Get error dialog first
  const dialogs = useAppDialogs();
  const { setShowShortcuts, setShowExportDialog, showErrorDialog } = dialogs;

  // Use custom hooks for app logic
  const {
    setMode,
    setActiveCodec,
    handleFKey,
    toggleOverlay,
    clearOverlays,
    availableOverlays,
  } = useMode();
  const { loadFile: loadDebugYuv } = useYuvDiff();

  // Pending YUV path — set when user picks a file, cleared after dialog confirm/cancel
  const [pendingYuvPath, setPendingYuvPath] = useState<string | null>(null);

  const {
    fileInfo,
    openError,
    setOpenError,
    handleOpenFile,
    openFileAtPath,
    handleCloseFile,
    handleOpenDependentFile,
  } = useAppFileOperations({
    onError: showErrorDialog,
    onCodecChange: setActiveCodec,
    onFileOpened: addRecentFile,
  });

  const exportEvidenceBundle = useExportEvidenceBundle();

  // Same condition `mainContent` below uses to decide whether to render the real UI vs. the
  // welcome screen -- see useOpenFileStatus's doc for why the main process needs to know this.
  useOpenFileStatus(Boolean(fileInfo?.success) && frames.length > 0);

  // Keyboard shortcuts (frame / key-frame navigation, dialogs, file, fullscreen, F-keys)
  const { onShowShortcuts } = useAppShortcuts({
    frames,
    currentFrameIndex,
    setCurrentFrameIndex,
    filePath,
    openFileAtPath,
    handleOpenFile,
    handleCloseFile,
    handleFKey,
    setShowShortcuts,
    setShowExportDialog,
    setShowGoToFrame,
  });

  useLayoutMenuEvents(saveLayout, loadLayout, resetLayout);
  useOptionsMenuEvents();
  useOverlayMenuEvents(toggleOverlay, clearOverlays, availableOverlays);
  useModeMenuEvents(setMode);
  useSidecarLifecycleEvents({ showErrorDialog });
  useFileMenuEvents({
    openFileAtPath,
    handleOpenFile,
    handleCloseFile,
    handleOpenDependentFile,
    exportEvidenceBundle,
    setShowExportDialog,
    setShowShortcuts,
    setPendingYuvPath,
  });

  // Welcome screen
  const welcomeScreen = (
    <WelcomeContainer
      onOpenFile={handleOpenFile}
      openFileAtPath={openFileAtPath}
      error={openError || error}
      onShowShortcuts={onShowShortcuts}
      recentFiles={recentFiles}
      removeRecentFile={removeRecentFile}
    />
  );

  // Error state when file is opened but no frames are loaded
  const noFramesError = (
    <div
      style={{
        display: "flex",
        flexDirection: "column",
        alignItems: "center",
        justifyContent: "center",
        height: "100vh",
        gap: "16px",
        color: "var(--text-muted, #888)",
      }}
    >
      <h2>No Frames Available</h2>
      <p>The file was opened but no frames could be loaded.</p>
      <p>Check the console for debug logs.</p>
      <button onClick={handleOpenFile}>Open Different File</button>
    </div>
  );

  // Main content when file is loaded. The panel lists and components are module-level
  // constants (AppPanels.tsx) so DockableLayout never remounts them.
  const mainContent =
    frames.length > 0 ? (
      <DockableLayout
        pinnedLeftPanel={STREAM_PANEL}
        leftPanels={LEFT_PANELS}
        mainView={MainViewFromContext}
        topPanels={TOP_PANELS}
        bottomRowPanels={BOTTOM_ROW_PANELS}
      />
    ) : null;

  return (
    <>
      <ErrorBoundary>
        <div className="app">
          {/* macOS: no custom TitleBar (native menu + native traffic-light window controls are
              used instead, see shouldShowTitleBar's doc) -- this is just a bare drag region behind
              the traffic lights, colored to match the status bar instead of Electron's unstyled
              default (white) title bar. `main.ts`'s `titleBarStyle: "hiddenInset"` is what makes
              the traffic lights float over this instead of drawing their own separate white bar. */}
          {isMacOS() && !shouldShowTitleBar() && (
            <div className="mac-titlebar-spacer" />
          )}
          {/* Custom TitleBar for Windows/Linux only */}
          {shouldShowTitleBar() && (
            <TitleBar
              fileName={fileInfo?.path || "Bitvue"}
              onOpenFile={handleOpenFile}
              onOpenDependentFile={handleOpenDependentFile}
              onCloseFile={handleCloseFile}
              onQuit={() => closeWindow()}
              onShowShortcuts={() => setShowShortcuts(true)}
              onModeChange={setMode}
            />
          )}

          {/* Open failures while a stream is already on screen (opening B for a compare:
              open, index or workspace creation, #899) -- the welcome screen shows openError
              itself. Outside .app-container, whose direct div children are full height. */}
          {openError && (compareWorkspace || fileInfo?.success) && (
            <div className="compare-warning" role="alert">
              <span className="warning-icon">⚠</span>
              <span className="compare-warning-message">{openError}</span>
              <button
                type="button"
                className="compare-warning-dismiss"
                aria-label="Dismiss"
                title="Dismiss"
                onClick={() => setOpenError(null)}
              >
                ×
              </button>
            </div>
          )}

          <div className="app-container">
            {compareWorkspace ? (
              <CompareWorkspaceFromContext />
            ) : fileInfo?.success && frames.length > 0 ? (
              mainContent
            ) : fileInfo?.success && frames.length === 0 ? (
              noFramesError
            ) : (
              welcomeScreen
            )}
          </div>

          {/* Status Bar */}
          <StatusBar
            fileInfo={fileInfo}
            frameCount={frames.length}
            onShowShortcuts={() => setShowShortcuts(true)}
          />
        </div>
      </ErrorBoundary>

      <AppDialogs
        dialogs={dialogs}
        frames={frames}
        codec={streamInfo?.codec}
        width={streamInfo?.width}
        height={streamInfo?.height}
        showGoToFrame={showGoToFrame}
        onCloseGoToFrame={() => setShowGoToFrame(false)}
        currentFrameIndex={currentFrameIndex}
        onGoToFrame={setCurrentFrameIndex}
        pendingYuvPath={pendingYuvPath}
        onConfirmYuv={(path, params) => {
          setPendingYuvPath(null);
          void loadDebugYuv({ path, ...params });
        }}
        onCancelYuv={() => setPendingYuvPath(null)}
      />
    </>
  );
}

export default memo(App);
