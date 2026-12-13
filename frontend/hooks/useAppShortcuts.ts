/**
 * App-level keyboard shortcuts: frame / key-frame navigation, the dialogs, file open/close/reload,
 * fullscreen, mode F-keys and the selection events. The bindings themselves live in
 * useKeyboardNavigation; this builds the actions from the app's state.
 */

import { useCallback } from "react";
import { useKeyboardNavigation } from "./useKeyboardNavigation";
import { isKeyframe, type FrameInfo } from "../types/video";

export interface UseAppShortcutsParams {
  frames: FrameInfo[];
  currentFrameIndex: number;
  setCurrentFrameIndex: (index: number) => void;
  filePath: string | null;
  openFileAtPath: (path: string) => void | Promise<void>;
  handleOpenFile: () => void | Promise<void>;
  handleCloseFile: () => void | Promise<void>;
  handleFKey: (fKey: number) => boolean;
  setShowShortcuts: (show: boolean) => void;
  setShowExportDialog: (show: boolean) => void;
  setShowGoToFrame: (show: boolean) => void;
}

export function useAppShortcuts({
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
}: UseAppShortcutsParams) {
  // ── Frame navigation callbacks ────────────────────────────────────────
  const onPreviousFrame = useCallback(() => {
    if (currentFrameIndex > 0) setCurrentFrameIndex(currentFrameIndex - 1);
  }, [currentFrameIndex, setCurrentFrameIndex]);

  const onNextFrame = useCallback(() => {
    if (frames.length > 0 && currentFrameIndex < frames.length - 1) {
      setCurrentFrameIndex(currentFrameIndex + 1);
    }
  }, [currentFrameIndex, frames.length, setCurrentFrameIndex]);

  const onFirstFrame = useCallback(() => {
    setCurrentFrameIndex(0);
  }, [setCurrentFrameIndex]);

  const onLastFrame = useCallback(() => {
    if (frames.length > 0) setCurrentFrameIndex(frames.length - 1);
  }, [frames.length, setCurrentFrameIndex]);

  // I-frame navigation
  const onPreviousKeyFrame = useCallback(() => {
    for (let i = currentFrameIndex - 1; i >= 0; i--) {
      const f = frames[i];
      if (f && isKeyframe(f.frame_type, f.key_frame)) {
        setCurrentFrameIndex(i);
        return;
      }
    }
  }, [currentFrameIndex, frames, setCurrentFrameIndex]);

  const onNextKeyFrame = useCallback(() => {
    for (let i = currentFrameIndex + 1; i < frames.length; i++) {
      const f = frames[i];
      if (f && isKeyframe(f.frame_type, f.key_frame)) {
        setCurrentFrameIndex(i);
        return;
      }
    }
  }, [currentFrameIndex, frames, setCurrentFrameIndex]);

  const onShowShortcuts = useCallback(
    () => setShowShortcuts(true),
    [setShowShortcuts],
  );

  const onGoToFrame = useCallback(
    () => setShowGoToFrame(true),
    [setShowGoToFrame],
  );

  const onSaveFrame = useCallback(() => {
    // Dispatch synthetic event to trigger export of current frame
    window.dispatchEvent(new CustomEvent("save-current-frame"));
  }, []);

  const onReloadFile = useCallback(() => {
    if (filePath) void openFileAtPath(filePath);
  }, [filePath, openFileAtPath]);

  const onToggleFullscreen = useCallback(() => {
    // Browser fullscreen API (Electron's renderer supports it)
    if (!document.fullscreenElement) {
      void document.documentElement.requestFullscreen();
    } else {
      void document.exitFullscreen();
    }
  }, []);

  const onEscape = useCallback(() => {
    // Exit fullscreen if active
    if (document.fullscreenElement) {
      void document.exitFullscreen();
      return;
    }
    // Clear selection
    window.dispatchEvent(new CustomEvent("clear-selection"));
  }, []);

  const onUndoSelection = useCallback(() => {
    window.dispatchEvent(new CustomEvent("undo-selection"));
  }, []);

  const onCopyBlockInfo = useCallback(() => {
    window.dispatchEvent(new CustomEvent("copy-block-info"));
  }, []);

  const onShowExport = useCallback(
    () => setShowExportDialog(true),
    [setShowExportDialog],
  );

  // Keyboard navigation
  useKeyboardNavigation({
    currentIndex: currentFrameIndex,
    totalFrames: frames.length,
    callbacks: {
      onPreviousFrame,
      onNextFrame,
      onFirstFrame,
      onLastFrame,
      onPreviousKeyFrame,
      onNextKeyFrame,
    },
    onShowShortcuts,
    onGoToFrame,
    onOpenFile: handleOpenFile,
    onCloseFile: handleCloseFile,
    onShowExport,
    onSaveFrame,
    onFKey: handleFKey,
    onReloadFile,
    onToggleFullscreen,
    onEscape,
    onUndoSelection,
    onCopyBlockInfo,
  });

  return { onShowShortcuts };
}
