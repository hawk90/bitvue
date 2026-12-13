/**
 * The main window's dialogs: keyboard shortcuts, error, export (lazy-loaded), go to frame and the
 * debug YUV load dialog.
 */

import { lazy, Suspense } from "react";
import { ErrorBoundary } from "./ErrorBoundary";
import { GoToFrameDialog } from "./GoToFrameDialog";
import type { UseAppDialogsReturn } from "../hooks/useAppDialogs";
import type { FrameInfo } from "../types/video";

// Lazy load dialog components - only loaded when needed
const KeyboardShortcutsDialog = lazy(() =>
  import("./KeyboardShortcutsDialog").then((m) => ({
    default: m.KeyboardShortcutsDialog,
  })),
);

const ErrorDialog = lazy(() =>
  import("./ErrorDialog").then((m) => ({
    default: m.ErrorDialog,
  })),
);

const ExportDialog = lazy(() =>
  import("./ExportDialog").then((m) => ({
    default: m.ExportDialog,
  })),
);

const LoadDebugYuvDialog = lazy(() =>
  import("./panels/LoadDebugYuvDialog").then((m) => ({
    default: m.LoadDebugYuvDialog,
  })),
);

// Loading fallback for lazy-loaded components
function DialogLoadingFallback() {
  return <div className="dialog-loading">Loading...</div>;
}

/**
 * Wrapper component for lazy-loaded dialogs with error boundary
 * Catches errors during component loading and rendering
 */
function LazyDialogWrapper({
  children,
  fallback,
}: {
  children: React.ReactNode;
  fallback: React.ReactNode;
}) {
  return (
    <ErrorBoundary
      fallback={() => <div className="dialog-error">Failed to load dialog</div>}
    >
      <Suspense fallback={fallback}>{children}</Suspense>
    </ErrorBoundary>
  );
}

type DebugYuvParams = Parameters<
  React.ComponentProps<typeof LoadDebugYuvDialog>["onConfirm"]
>[0];

interface AppDialogsProps {
  dialogs: UseAppDialogsReturn;
  frames: FrameInfo[];
  codec?: string;
  width?: number;
  height?: number;
  showGoToFrame: boolean;
  onCloseGoToFrame: () => void;
  currentFrameIndex: number;
  onGoToFrame: (frameIndex: number) => void;
  /** Raw YUV file picked from Debug > Open debug YUV, waiting for its load dialog. */
  pendingYuvPath: string | null;
  onConfirmYuv: (path: string, params: DebugYuvParams) => void;
  onCancelYuv: () => void;
}

export function AppDialogs({
  dialogs,
  frames,
  codec,
  width,
  height,
  showGoToFrame,
  onCloseGoToFrame,
  currentFrameIndex,
  onGoToFrame,
  pendingYuvPath,
  onConfirmYuv,
  onCancelYuv,
}: AppDialogsProps) {
  const {
    showShortcuts,
    setShowShortcuts,
    showExportDialog,
    setShowExportDialog,
    errorDialog,
    closeErrorDialog,
  } = dialogs;

  return (
    <>
      {/* Keyboard Shortcuts Dialog */}
      <LazyDialogWrapper fallback={<DialogLoadingFallback />}>
        <KeyboardShortcutsDialog
          isOpen={showShortcuts}
          onClose={() => setShowShortcuts(false)}
        />
      </LazyDialogWrapper>

      {/* Error Dialog */}
      <LazyDialogWrapper fallback={<DialogLoadingFallback />}>
        <ErrorDialog
          isOpen={errorDialog.isOpen}
          title={errorDialog.title}
          message={errorDialog.message}
          details={errorDialog.details}
          errorCode={errorDialog.errorCode}
          onClose={closeErrorDialog}
        />
      </LazyDialogWrapper>

      {/* Export Dialog */}
      <LazyDialogWrapper fallback={<DialogLoadingFallback />}>
        <ExportDialog
          isOpen={showExportDialog}
          onClose={() => setShowExportDialog(false)}
          frames={frames}
          codec={codec}
          width={width}
          height={height}
        />
      </LazyDialogWrapper>

      {/* Go To Frame Dialog */}
      <GoToFrameDialog
        isOpen={showGoToFrame}
        onClose={onCloseGoToFrame}
        currentIndex={currentFrameIndex}
        totalFrames={frames.length}
        onGoTo={onGoToFrame}
      />

      {/* Load Debug YUV Dialog */}
      {pendingYuvPath && (
        <Suspense fallback={null}>
          <LoadDebugYuvDialog
            filePath={pendingYuvPath}
            onConfirm={(params) => onConfirmYuv(pendingYuvPath, params)}
            onCancel={onCancelYuv}
          />
        </Suspense>
      )}
    </>
  );
}
