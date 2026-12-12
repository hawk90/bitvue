/**
 * Main Video Viewer Panel
 *
 * Core video display with frame navigation
 * Main viewer
 *
 * Split into subcomponents for better maintainability:
 * - VideoCanvas: Canvas rendering with zoom/pan
 * - FrameNavigationControls: Frame navigation buttons and input
 * - PlaybackControls: Play/pause and speed controls
 * - ModeSelector: Visualization mode dropdown
 * - ZoomControls: Zoom in/out/reset buttons
 * - StatusBar: Bottom status bar with info
 */

import { useState, useRef, useEffect, useCallback, memo } from "react";
import {
  getDecodedFrameYuvCancellable,
  getDebugYuvFrame,
  getFrameAnalysis,
  bridgeYuvToFrame,
  getContextMenuItems,
  type ContextMenuItemWire,
} from "../../../services/electronBridgeService";
import { useExportEvidenceBundle } from "../../../hooks/useExportEvidenceBundle";
import { ContextMenu } from "../../ContextMenu";
import { useMode } from "../../../contexts/ModeContext";
import { CodecBadge } from "./ModeSelector";
import { OverlayToggleBar } from "./OverlayToggleBar";
import { DeblockingView } from "../../Player/views/DeblockingView";
import { ResidualsView } from "../../Player/views/ResidualsView";
import { AV1FeaturesView } from "../../Player/views/AV1FeaturesView";
import { useFrameData } from "../../../contexts/FrameDataContext";
import { createLogger } from "../../../utils/logger";
import { useCanvasInteraction } from "../../../hooks/useCanvasInteraction";
import { useAv1Features } from "../../../hooks/useAv1Features";
import { ZOOM, TIMING } from "../../../constants/ui";
import { computeFitZoom } from "../../../utils/fitZoom";
import { MENU_EVENTS } from "../../../../bitvue-desktop/electron/menuEvents";
import { VideoCanvas } from "./VideoCanvas";
import type { SpatialBlockRect } from "../../../utils/spatialBlockHitTest";
import {
  YUVFrame,
  Colorspace,
  type ChannelMode,
} from "../../../utils/yuvRenderer";
import { useYuvDiff } from "../../../contexts/YuvDiffContext";
import { useSelection } from "../../../contexts/SelectionContext";
import { FrameNavigationControls } from "./FrameNavigationControls";
import { PlaybackControls } from "./PlaybackControls";
import { ModeSelector } from "./ModeSelector";
import { ZoomControls } from "./ZoomControls";
import { StatusBar } from "./StatusBar";
import type { FrameAnalysisData } from "../../../types/video";

import "./YuvViewerPanel.css";

const logger = createLogger("YuvViewerPanel");

interface YuvViewerPanelProps {
  currentFrameIndex: number;
  totalFrames: number;
  onFrameChange: (frameIndex: number) => void;
}

export const YuvViewerPanel = memo(function YuvViewerPanel({
  currentFrameIndex,
  totalFrames,
  onFrameChange,
}: YuvViewerPanelProps) {
  const {
    currentMode,
    setMode,
    availableModes,
    availableOverlays,
    activeOverlays,
    toggleOverlay,
    activeCodec,
    handleFKey,
  } = useMode();
  const { frames, setFrames } = useFrameData();

  // Image and loading state
  const [frameImage, setFrameImage] = useState<HTMLImageElement | null>(null);
  const [isLoading, setIsLoading] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  // Retry counter — incrementing triggers a reload via useEffect
  const [retryCount, setRetryCount] = useState(0);

  // Decoded-pixel state, via the Electron bridge (no base64) -- getDecodedFrameYuv for the real
  // stream, or getDebugYuvFrame when a debug YUV reference is loaded (see the debugYuvLoaded
  // branch below); both converge on the same bridgeYuvToFrame conversion.
  const [decodedFrame, setDecodedFrame] = useState<YUVFrame | null>(null);

  // Analysis data state
  const [frameAnalysis, setFrameAnalysis] = useState<FrameAnalysisData | null>(
    null,
  );

  // Canvas interaction (zoom, pan, drag)
  const {
    zoom,
    pan,
    isDragging,
    zoomIn: zoomInRaw,
    zoomOut: zoomOutRaw,
    resetZoom: resetZoomRaw,
    setZoom,
    setPan,
    handlers: canvasHandlers,
  } = useCanvasInteraction({
    minZoom: ZOOM.MIN,
    maxZoom: ZOOM.MAX,
    zoomStep: ZOOM.STEP,
    requireModifierKey: true,
  });

  // INT-01: Fit/100%/200% zoom presets (previously documented-but-empty `1`/`2`/`3` shortcut
  // stubs in keyboardShortcuts.ts -- see handleKeyDown below for the real bindings). "Fit"
  // needs the canvas container's actual on-screen size, which only VideoCanvas's DOM owns --
  // measured via this ref rather than duplicating VideoCanvas's own layout.
  const canvasContainerRef = useRef<HTMLDivElement>(null);

  // #952: the player starts in "fit" mode -- the zoom follows the area's size (window resize,
  // panel drag, toolbar wrap) and the frame size, so the whole picture is always visible. Any
  // explicit zoom (+/-, 100%, 200%, reset, Ctrl+wheel) leaves fit mode; Fit (key "1") returns.
  // At a fixed 100% the default window cut the bottom of a 320x240 clip and the minimum window
  // showed less than half of it.
  const [fitMode, setFitMode] = useState(true);

  // Same three-way fallback VideoCanvas.tsx uses internally for its own logical canvas size
  // -- this must match, or "Fit" would compute against the wrong frame dimensions.
  const logicalWidth = decodedFrame?.width ?? frameImage?.width ?? 640;
  const logicalHeight = decodedFrame?.height ?? frameImage?.height ?? 360;

  const applyFit = useCallback(() => {
    const container = canvasContainerRef.current;
    if (!container) return;
    const fitZoom = computeFitZoom(
      { width: container.clientWidth, height: container.clientHeight },
      { width: logicalWidth, height: logicalHeight },
      ZOOM.MIN,
      ZOOM.MAX,
    );
    if (fitZoom === null) return;
    setZoom(fitZoom);
    setPan({ x: 0, y: 0 });
  }, [logicalWidth, logicalHeight, setZoom, setPan]);

  const zoomToFit = useCallback(() => {
    setFitMode(true);
    applyFit();
  }, [applyFit]);

  const zoomIn = useCallback(() => {
    setFitMode(false);
    zoomInRaw();
  }, [zoomInRaw]);

  const zoomOut = useCallback(() => {
    setFitMode(false);
    zoomOutRaw();
  }, [zoomOutRaw]);

  const resetZoom = useCallback(() => {
    setFitMode(false);
    resetZoomRaw();
  }, [resetZoomRaw]);

  const zoomTo100 = useCallback(() => {
    setFitMode(false);
    setZoom(1);
    setPan({ x: 0, y: 0 });
  }, [setZoom, setPan]);

  const zoomTo200 = useCallback(() => {
    setFitMode(false);
    setZoom(Math.min(ZOOM.MAX, 2));
    setPan({ x: 0, y: 0 });
  }, [setZoom, setPan]);

  // Ctrl/Cmd+wheel zooms (useCanvasInteraction); a plain wheel does not, so it keeps fit mode.
  const handleCanvasWheel = useCallback(
    (e: React.WheelEvent | WheelEvent) => {
      if (e.ctrlKey || e.metaKey) setFitMode(false);
      canvasHandlers.onWheel(e);
    },
    [canvasHandlers],
  );

  // Fit mode: refit whenever the canvas area or the frame size changes. `currentMode` is a
  // dependency because the analysis views (F5 etc.) unmount VideoCanvas and with it the
  // container this observes; coming back mounts a new one.
  useEffect(() => {
    if (!fitMode) return;
    applyFit();
    const container = canvasContainerRef.current;
    if (!container || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => applyFit());
    observer.observe(container);
    return () => observer.disconnect();
  }, [fitMode, applyFit, currentMode]);

  // Playback state
  const [isPlaying, setIsPlaying] = useState(false);
  const [isLooping, setIsLooping] = useState(false);
  const [playbackSpeed, setPlaybackSpeed] = useState(1);
  const playbackTimerRef = useRef<number | null>(null);

  // Color space and channel display
  const [colorspace, setColorspace] = useState<Colorspace>(Colorspace.BT709);
  const [channelMode, setChannelMode] = useState<ChannelMode>("all");

  // Debug YUV diff state
  const {
    isLoaded: debugYuvLoaded,
    displayMode: debugDisplayMode,
    amplifyFactor: debugAmplifyFactor,
  } = useYuvDiff();

  // Right-click context menu (Phase 7.6, "Player" scope) -- see ContextMenu component doc.
  const exportEvidence = useExportEvidenceBundle();
  const { selection, setSpatialBlockSelection } = useSelection();
  const [contextMenu, setContextMenu] = useState<{
    x: number;
    y: number;
    items: ContextMenuItemWire[];
  } | null>(null);

  const handleCanvasContextMenu = useCallback(
    (event: React.MouseEvent) => {
      event.preventDefault();
      // Same has_selection/has_byte_range convention as Timeline.tsx/HexViewTab.tsx.
      const hasSelection = selection?.frame?.frameIndex !== undefined;
      const hasByteRange = selection?.bitRange != null;
      const x = event.clientX;
      const y = event.clientY;
      getContextMenuItems("Player", hasSelection, hasByteRange)
        .then((items) => setContextMenu({ x, y, items }))
        .catch(() => setContextMenu(null));
    },
    [selection],
  );

  // INT-01: click (not drag-pan) -> spatialBlock select, completing one of the two missing legs
  // of IA_TRISYNC_PANELS_PRESENT's Player row.
  const handleSpatialBlockClick = useCallback(
    (block: SpatialBlockRect) => {
      setSpatialBlockSelection(block, currentFrameIndex, "main");
    },
    [setSpatialBlockSelection, currentFrameIndex],
  );

  const handleContextMenuSelect = useCallback(
    (command: string) => {
      if (command === "Export.EvidenceBundle") {
        void exportEvidence();
      } else if (command === "Copy.Selection") {
        // Copies the currently *selected* (clicked, persisted) block -- not whatever pixel is
        // transiently under the cursor, which the INT-01 hover tooltip shows but has no
        // click-triggered mechanism to copy (see PARITY_CHECKLIST.md INT-01 note).
        const block = selection?.temporal?.block;
        const frameIndex = selection?.frame?.frameIndex;
        if (block) {
          void navigator.clipboard.writeText(
            `Frame ${frameIndex ?? "?"}: block ${block.w}x${block.h} @ (${block.x}, ${block.y})`,
          );
        }
      }
      // Toggle.DetailMode isn't wired to a real action yet -- deliberately out of scope for this
      // pass (see Phase 7.6 doc).
    },
    [exportEvidence, selection],
  );

  // Load frame and analysis data when currentFrameIndex changes
  useEffect(() => {
    let cancelled = false;
    // Set only while a real (non-debug-YUV) decode is in flight -- calling this on cleanup tells
    // bitvue-sidecar to stop decoding a frame the user already scrubbed past, instead of just
    // discarding the result client-side once it eventually arrives (see decode_session.rs's
    // cancel_flag wiring and SidecarClient.getDecodedFrameYuvCancellable's doc).
    let cancelDecode: (() => void) | null = null;

    const loadFrame = async (frameIndex: number) => {
      setIsLoading(true);
      setLoadError(null);
      try {
        // When debug YUV is loaded, fetch via the bridge's getDebugYuvFrame instead -- same
        // raw-bytes wire shape as getDecodedFrameYuv, so both paths converge on bridgeYuvToFrame.
        if (debugYuvLoaded) {
          const debugFrame = await getDebugYuvFrame(
            frameIndex,
            debugDisplayMode,
            debugDisplayMode === "amplified" ? debugAmplifyFactor : undefined,
          );
          if (cancelled) return;
          setDecodedFrame(bridgeYuvToFrame(debugFrame));
          setFrameImage(null);
          setIsLoading(false);
          return;
        }

        // Real decode path, via the Electron bridge -- AV1/IVF only, matches this app's stream
        // "A" convention (see FileStateContext/electronBridgeService callers).
        const { promise, cancel } = getDecodedFrameYuvCancellable(
          "A",
          frameIndex,
        );
        cancelDecode = cancel;
        const decoded = await promise;

        if (cancelled) return;

        setDecodedFrame(bridgeYuvToFrame(decoded));
        setFrameImage(null);
        logger.debug(
          "Loaded YUV frame:",
          frameIndex,
          "size:",
          decoded.width,
          "x",
          decoded.height,
        );
      } catch (error) {
        if (cancelled) return;
        logger.error("Failed to load frame:", error);
        setLoadError("Failed to load frame — check console for details");
      } finally {
        if (!cancelled) setIsLoading(false);
      }
    };

    const loadFrameAnalysis = async (frameIndex: number) => {
      try {
        const result = await getFrameAnalysis(frameIndex);

        if (cancelled) return;

        // Update frame with analysis data
        setFrameAnalysis(result);

        // Merge analysis data into frames context
        setFrames((prevFrames) => {
          const newFrames = [...prevFrames];
          if (newFrames[frameIndex]) {
            newFrames[frameIndex] = {
              ...newFrames[frameIndex],
              qp_grid: result.qp_grid,
              energy_grid: result.energy_grid,
              bit_grid: result.bit_grid,
              mv_grid: result.mv_grid,
              partition_grid: result.partition_grid,
              prediction_mode_grid: result.prediction_mode_grid,
              transform_grid: result.transform_grid,
              mb_type_grid: result.mb_type_grid,
              ref_idx_grid: result.ref_idx_grid,
              width: result.width,
              height: result.height,
            };
          }
          return newFrames;
        });
      } catch (error) {
        if (cancelled) return;
        logger.error("Failed to load frame analysis:", error);
      }
    };

    // Run both loads in parallel
    Promise.all([
      loadFrame(currentFrameIndex),
      loadFrameAnalysis(currentFrameIndex),
    ]).catch((err) => {
      logger.error("Frame load error:", err);
    });

    return () => {
      cancelled = true;
      cancelDecode?.();
    };
  }, [
    currentFrameIndex,
    retryCount,
    setFrames,
    debugYuvLoaded,
    debugDisplayMode,
    debugAmplifyFactor,
  ]);

  // Frame navigation callbacks
  const goToPrevFrame = useCallback(() => {
    if (currentFrameIndex > 0) {
      onFrameChange(currentFrameIndex - 1);
    }
  }, [currentFrameIndex, onFrameChange]);

  const goToNextFrame = useCallback(() => {
    if (currentFrameIndex < totalFrames - 1) {
      onFrameChange(currentFrameIndex + 1);
    }
  }, [currentFrameIndex, totalFrames, onFrameChange]);

  const goToFirstFrame = useCallback(() => {
    onFrameChange(0);
  }, [onFrameChange]);

  const goToLastFrame = useCallback(() => {
    onFrameChange(totalFrames - 1);
  }, [totalFrames, onFrameChange]);

  // Playback control
  const togglePlay = useCallback(() => {
    setIsPlaying((prev) => !prev);
  }, []);

  // Handle playback with timer
  useEffect(() => {
    if (!isPlaying) {
      if (playbackTimerRef.current) {
        clearTimeout(playbackTimerRef.current);
        playbackTimerRef.current = null;
      }
      return;
    }

    const interval = TIMING.AUTO_PLAY_INTERVAL / playbackSpeed;
    playbackTimerRef.current = setTimeout(() => {
      if (currentFrameIndex < totalFrames - 1) {
        onFrameChange(currentFrameIndex + 1);
      } else if (isLooping) {
        onFrameChange(0);
      } else {
        setIsPlaying(false);
      }
    }, interval) as unknown as number;

    return () => {
      if (playbackTimerRef.current) {
        clearTimeout(playbackTimerRef.current);
      }
    };
  }, [
    isPlaying,
    isLooping,
    currentFrameIndex,
    totalFrames,
    playbackSpeed,
    onFrameChange,
  ]);

  // Cleanup on unmount
  useEffect(() => {
    return () => {
      if (playbackTimerRef.current) {
        clearTimeout(playbackTimerRef.current);
      }
    };
  }, []);

  // Color space, channel mode, and loop events from menus/keyboard
  useEffect(() => {
    const onColorBT601 = () => setColorspace(Colorspace.BT601);
    const onColorBT709 = () => setColorspace(Colorspace.BT709);
    const onColorBT2020 = () => setColorspace(Colorspace.BT2020);
    const onColorYuvRgb = () => setColorspace(Colorspace.BT709); // YUV-as-RGB: same matrix but skip offset
    const onColorYuvGbr = () => setColorspace(Colorspace.BT709); // placeholder
    const onChannelY = () => setChannelMode((m) => (m === "Y" ? "all" : "Y"));
    const onChannelU = () => setChannelMode((m) => (m === "U" ? "all" : "U"));
    const onChannelV = () => setChannelMode((m) => (m === "V" ? "all" : "V"));
    const onChannelAll = () => setChannelMode("all");
    const onLoopPlayback = () => setIsLooping((v) => !v);

    window.addEventListener(MENU_EVENTS.colorBt601, onColorBT601);
    window.addEventListener(MENU_EVENTS.colorBt709, onColorBT709);
    window.addEventListener(MENU_EVENTS.colorBt2020, onColorBT2020);
    window.addEventListener(MENU_EVENTS.colorYuvAsRgb, onColorYuvRgb);
    window.addEventListener(MENU_EVENTS.colorYuvAsGbr, onColorYuvGbr);
    window.addEventListener("viewer-channel-y", onChannelY);
    window.addEventListener("viewer-channel-u", onChannelU);
    window.addEventListener("viewer-channel-v", onChannelV);
    window.addEventListener("viewer-channel-all", onChannelAll);
    window.addEventListener("menu-loop-playback", onLoopPlayback);
    return () => {
      window.removeEventListener(MENU_EVENTS.colorBt601, onColorBT601);
      window.removeEventListener(MENU_EVENTS.colorBt709, onColorBT709);
      window.removeEventListener(MENU_EVENTS.colorBt2020, onColorBT2020);
      window.removeEventListener(MENU_EVENTS.colorYuvAsRgb, onColorYuvRgb);
      window.removeEventListener(MENU_EVENTS.colorYuvAsGbr, onColorYuvGbr);
      window.removeEventListener("viewer-channel-y", onChannelY);
      window.removeEventListener("viewer-channel-u", onChannelU);
      window.removeEventListener("viewer-channel-v", onChannelV);
      window.removeEventListener("viewer-channel-all", onChannelAll);
      window.removeEventListener("menu-loop-playback", onLoopPlayback);
    };
  }, []);

  // Keyboard shortcuts
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement;
      if (["INPUT", "SELECT", "TEXTAREA"].includes(target.tagName)) return;
      switch (e.key) {
        case " ":
          if (!e.ctrlKey && !e.metaKey && !e.shiftKey) {
            e.preventDefault();
            togglePlay();
          }
          break;
        case "ArrowLeft":
          e.preventDefault();
          goToPrevFrame();
          break;
        case "ArrowRight":
          e.preventDefault();
          goToNextFrame();
          break;
        case "Home":
          e.preventDefault();
          goToFirstFrame();
          break;
        case "End":
          e.preventDefault();
          goToLastFrame();
          break;
        case "+":
        case "=":
          e.preventDefault();
          zoomIn();
          break;
        case "-":
          e.preventDefault();
          zoomOut();
          break;
        case "0":
          if (e.ctrlKey || e.metaKey) {
            e.preventDefault();
            resetZoom();
          }
          break;
        case "1":
          if (!e.ctrlKey && !e.metaKey && !e.altKey) {
            e.preventDefault();
            zoomToFit();
          }
          break;
        case "2":
          if (!e.ctrlKey && !e.metaKey && !e.altKey) {
            e.preventDefault();
            zoomTo100();
          }
          break;
        case "3":
          if (!e.ctrlKey && !e.metaKey && !e.altKey) {
            e.preventDefault();
            zoomTo200();
          }
          break;
        case "F1":
        case "F2":
        case "F3":
        case "F4":
        case "F5":
        case "F6":
        case "F7":
        case "F8":
        case "F9":
        case "F10":
        case "F11":
        case "F12": {
          const fNum = parseInt(e.key.slice(1), 10);
          if (handleFKey(fNum)) e.preventDefault();
          break;
        }
      }
    };

    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [
    togglePlay,
    goToPrevFrame,
    goToNextFrame,
    goToFirstFrame,
    goToLastFrame,
    zoomIn,
    zoomOut,
    resetZoom,
    zoomToFit,
    zoomTo100,
    zoomTo200,
    handleFKey,
  ]);

  const currentFrame = frames[currentFrameIndex] || null;

  // Fetch AV1 advanced features when in an AV1-specific mode
  const { av1Features } = useAv1Features(
    currentFrameIndex,
    activeCodec,
    currentMode,
  );

  return (
    <div className="yuv-viewer">
      {/* Toolbar */}
      <div className="yuv-toolbar">
        <FrameNavigationControls
          currentFrameIndex={currentFrameIndex}
          totalFrames={totalFrames}
          onFirstFrame={goToFirstFrame}
          onPrevFrame={goToPrevFrame}
          onNextFrame={goToNextFrame}
          onLastFrame={goToLastFrame}
          onFrameChange={onFrameChange}
        />

        <div className="yuv-toolbar-divider"></div>

        <PlaybackControls
          isPlaying={isPlaying}
          playbackSpeed={playbackSpeed}
          onTogglePlay={togglePlay}
          onSpeedChange={setPlaybackSpeed}
        />

        <div className="yuv-toolbar-divider"></div>

        <CodecBadge codec={activeCodec} />

        <ModeSelector
          currentMode={currentMode}
          onModeChange={setMode}
          availableModes={availableModes}
        />

        <OverlayToggleBar
          availableOverlays={availableOverlays}
          activeOverlays={activeOverlays}
          onToggle={toggleOverlay}
        />

        <ZoomControls
          zoom={zoom}
          onZoomIn={zoomIn}
          onZoomOut={zoomOut}
          onResetZoom={resetZoom}
          onZoomToFit={zoomToFit}
        />
      </div>

      {/* Canvas Area or Analysis View */}
      {currentMode === "deblocking" || currentMode === "loop-filter" ? (
        <div className="yuv-analysis-view-container">
          <DeblockingView
            frame={currentFrame}
            width={decodedFrame?.width ?? frameImage?.width ?? 1920}
            height={decodedFrame?.height ?? frameImage?.height ?? 1080}
            codec={activeCodec ?? undefined}
            yuvData={decodedFrame ?? undefined}
            colorspace={colorspace}
            zoom={zoom}
            containerRef={canvasContainerRef}
          />
        </div>
      ) : currentMode === "residuals" ? (
        <div className="yuv-analysis-view-container">
          <ResidualsView
            frame={currentFrame}
            width={decodedFrame?.width ?? frameImage?.width ?? 1920}
            height={decodedFrame?.height ?? frameImage?.height ?? 1080}
          />
        </div>
      ) : currentMode === "av1-features" ? (
        <div className="yuv-analysis-view-container">
          {/* "av1-features" is the legacy catch-all (reachable via the info-overlay menu, not an
              F-key -- see codecModeRegistry.ts) that shows all four sections side by side. The
              individual per-feature F-keys (cdef-filter/loop-restoration/film-grain/super-res)
              used to route here too, showing only their one section -- but each of those already
              has a real, data-driven video overlay in OverlayRenderer (Av1CdefRenderer/
              Av1LoopRestorationRenderer/Av1FilmGrainRenderer/Av1SuperResRenderer, matching
              codecModeRegistry.ts's per-key descriptions exactly), which this branch was
              permanently shadowing -- same bug as "coding-flow" (see that fix's commit). Now only
              the true catch-all stays here; the individual F-keys fall through to VideoCanvas
              below, which already receives `av1Features` and reaches OverlayRenderer's real
              per-mode cases. */}
          <AV1FeaturesView
            frame={currentFrame}
            width={decodedFrame?.width ?? frameImage?.width ?? 1920}
            height={decodedFrame?.height ?? frameImage?.height ?? 1080}
          />
        </div>
      ) : (
        <VideoCanvas
          frameImage={frameImage}
          currentFrameIndex={currentFrameIndex}
          currentFrame={currentFrame}
          currentMode={currentMode}
          zoom={zoom}
          pan={pan}
          onWheel={handleCanvasWheel}
          onMouseDown={canvasHandlers.onMouseDown}
          onMouseMove={canvasHandlers.onMouseMove}
          onMouseUp={canvasHandlers.onMouseUp}
          onContextMenu={handleCanvasContextMenu}
          onSpatialBlockClick={handleSpatialBlockClick}
          containerRef={canvasContainerRef}
          isDragging={isDragging}
          yuvData={decodedFrame ?? undefined}
          activeOverlays={activeOverlays}
          av1Features={av1Features ?? undefined}
          colorspace={colorspace}
          channelMode={channelMode}
        />
      )}

      {contextMenu && (
        <ContextMenu
          x={contextMenu.x}
          y={contextMenu.y}
          items={contextMenu.items}
          onSelect={handleContextMenuSelect}
          onClose={() => setContextMenu(null)}
        />
      )}

      {/* Loading and Placeholder States */}
      {isLoading && (
        <div className="yuv-loading-overlay">
          <span className="codicon codicon-loading codicon-spin"></span>
          <span>Loading frame {currentFrameIndex}...</span>
        </div>
      )}

      {loadError && !isLoading && (
        <div className="yuv-error-overlay">
          <span className="codicon codicon-error"></span>
          <span className="yuv-error-message">{loadError}</span>
          <button
            className="yuv-error-retry"
            onClick={() => setRetryCount((c) => c + 1)}
          >
            <span className="codicon codicon-refresh"></span>
            Retry
          </button>
        </div>
      )}

      {!frameImage && !decodedFrame && !isLoading && !loadError && (
        <div className="yuv-placeholder-overlay">
          <span className="codicon codicon-device-camera"></span>
          <span>No frame loaded</span>
          <span style={{ fontSize: "11px", opacity: 0.7 }}>
            Use arrow keys or toolbar to navigate
          </span>
        </div>
      )}

      {/* Status Bar */}
      <StatusBar
        currentFrameIndex={currentFrameIndex}
        totalFrames={totalFrames}
        currentMode={currentMode}
        zoom={zoom}
        isPlaying={isPlaying}
        playbackSpeed={playbackSpeed}
        availableModes={availableModes}
        // only the analysis of the frame on screen: the previous frame's stays in state until the
        // new one arrives
        analysisProvenance={
          frameAnalysis?.frame_index === currentFrameIndex
            ? frameAnalysis.provenance
            : undefined
        }
      />
    </div>
  );
});
