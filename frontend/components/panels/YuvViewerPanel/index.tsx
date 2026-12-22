/**
 * Main Video Viewer Panel
 *
 * Core video display with frame navigation
 * Main viewer
 *
 * Split into subcomponents for better maintainability:
 * - VideoCanvas: Canvas rendering with zoom/pan
 * - AnalysisView: Deblocking / Residuals / AV1 Features views shown instead of the canvas
 * - FrameNavigationControls: Frame navigation buttons and input
 * - PlaybackControls: Play/pause and speed controls
 * - ModeSelector: Visualization mode dropdown
 * - ZoomControls: Zoom in/out/reset buttons
 * - ViewerOverlays: Loading / error / no-frame overlays
 * - StatusBar: Bottom status bar with info
 *
 * and hooks: useViewerFrameLoad (decode + analysis), useViewerZoom (zoom/pan/fit),
 * usePlayback, usePlayerContextMenu, useViewerMenuEvents / useViewerKeyboard (window input).
 */

import { useCallback, memo } from "react";
import { ContextMenu } from "../../ContextMenu";
import { useMode } from "../../../contexts/ModeContext";
import { CodecBadge } from "./ModeSelector";
import { OverlayToggleBar } from "./OverlayToggleBar";
import { useFrameData } from "../../../contexts/FrameDataContext";
import { useYuvDiff } from "../../../contexts/YuvDiffContext";
import { useAv1Features } from "../../../hooks/useAv1Features";
import { VideoCanvas } from "./VideoCanvas";
import { FrameNavigationControls } from "./FrameNavigationControls";
import { PlaybackControls } from "./PlaybackControls";
import { ModeSelector } from "./ModeSelector";
import { ZoomControls } from "./ZoomControls";
import { StatusBar } from "./StatusBar";
import { AnalysisView, isAnalysisViewMode } from "./AnalysisView";
import { ViewerOverlays } from "./ViewerOverlays";
import { useViewerFrameLoad } from "./useViewerFrameLoad";
import { useViewerZoom } from "./useViewerZoom";
import { usePlayback } from "./usePlayback";
import { usePlayerContextMenu } from "./usePlayerContextMenu";
import { useViewerKeyboard, useViewerMenuEvents } from "./useViewerInput";

import "./YuvViewerPanel.css";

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
  const { frames, streamInfo } = useFrameData();
  const { isLoaded: debugYuvLoaded } = useYuvDiff();
  // No decoder for this codec in this build: no picture is requested, the overlays are drawn on
  // an empty frame-sized canvas, and the picture area says why. A loaded debug YUV reference
  // still supplies pictures.
  const noDecoderCodec =
    streamInfo?.decodeAvailable === false && !debugYuvLoaded
      ? streamInfo.codec
      : null;

  const {
    frameImage,
    decodedFrame,
    frameAnalysis,
    isLoading,
    loadError,
    retry,
  } = useViewerFrameLoad(currentFrameIndex, noDecoderCodec !== null);
  // The canvas size with no picture: the analysis of the frame on screen (its grids' coded
  // size), else the stream's size.
  const currentAnalysis =
    frameAnalysis?.frame_index === currentFrameIndex ? frameAnalysis : null;
  // A frame with no analysis data (scaffold): no overlay is drawn, a line under the picture
  // says why.
  const noAnalysisData = currentAnalysis?.provenance === "scaffold";
  const blankSize = noDecoderCodec
    ? {
        width: currentAnalysis?.width || streamInfo?.width || 0,
        height: currentAnalysis?.height || streamInfo?.height || 0,
      }
    : undefined;

  // Same three-way fallback VideoCanvas.tsx uses internally for its own logical canvas size
  // -- this must match, or "Fit" would compute against the wrong frame dimensions.
  const zoomState = useViewerZoom({
    frameWidth:
      decodedFrame?.width ?? frameImage?.width ?? (blankSize?.width || 640),
    frameHeight:
      decodedFrame?.height ?? frameImage?.height ?? (blankSize?.height || 360),
    remountKey: currentMode,
  });
  const { zoom, canvasContainerRef } = zoomState;

  const { isPlaying, playbackSpeed, setPlaybackSpeed, togglePlay, toggleLoop } =
    usePlayback({ currentFrameIndex, totalFrames, onFrameChange });

  const menu = usePlayerContextMenu(currentFrameIndex);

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

  const { colorspace, channelMode } = useViewerMenuEvents(toggleLoop);

  useViewerKeyboard({
    togglePlay,
    goToPrevFrame,
    goToNextFrame,
    goToFirstFrame,
    goToLastFrame,
    zoomIn: zoomState.zoomIn,
    zoomOut: zoomState.zoomOut,
    resetZoom: zoomState.resetZoom,
    zoomToFit: zoomState.zoomToFit,
    zoomTo100: zoomState.zoomTo100,
    zoomTo200: zoomState.zoomTo200,
    handleFKey,
  });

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
          onZoomIn={zoomState.zoomIn}
          onZoomOut={zoomState.zoomOut}
          onResetZoom={zoomState.resetZoom}
          onZoomToFit={zoomState.zoomToFit}
        />
      </div>

      {/* Canvas Area or Analysis View */}
      {isAnalysisViewMode(currentMode) ? (
        <AnalysisView
          mode={currentMode}
          frame={currentFrame}
          decodedFrame={decodedFrame}
          frameImage={frameImage}
          codec={activeCodec}
          colorspace={colorspace}
          zoom={zoom}
          containerRef={canvasContainerRef}
        />
      ) : (
        <VideoCanvas
          frameImage={frameImage}
          currentFrameIndex={currentFrameIndex}
          currentFrame={currentFrame}
          currentMode={currentMode}
          zoom={zoom}
          pan={zoomState.pan}
          onWheel={zoomState.handleCanvasWheel}
          onMouseDown={zoomState.canvasHandlers.onMouseDown}
          onMouseMove={zoomState.canvasHandlers.onMouseMove}
          onMouseUp={zoomState.canvasHandlers.onMouseUp}
          onContextMenu={menu.handleCanvasContextMenu}
          onSpatialBlockClick={menu.handleSpatialBlockClick}
          containerRef={canvasContainerRef}
          isDragging={zoomState.isDragging}
          yuvData={decodedFrame ?? undefined}
          blankSize={blankSize}
          overlaysEnabled={!noAnalysisData}
          activeOverlays={activeOverlays}
          av1Features={av1Features ?? undefined}
          colorspace={colorspace}
          channelMode={channelMode}
        />
      )}

      {menu.contextMenu && (
        <ContextMenu
          x={menu.contextMenu.x}
          y={menu.contextMenu.y}
          items={menu.contextMenu.items}
          onSelect={menu.handleContextMenuSelect}
          onClose={menu.closeContextMenu}
        />
      )}

      {/* Loading and Placeholder States */}
      <ViewerOverlays
        currentFrameIndex={currentFrameIndex}
        isLoading={isLoading}
        loadError={loadError}
        hasFrame={Boolean(frameImage || decodedFrame)}
        onRetry={retry}
        noDecoderCodec={noDecoderCodec}
        noAnalysisData={noAnalysisData}
      />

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
        analysisProvenance={currentAnalysis?.provenance}
        analysisField={
          currentAnalysis?.fields && currentAnalysis.field !== undefined
            ? {
                index: currentAnalysis.field,
                count: currentAnalysis.fields.length,
                parity:
                  currentAnalysis.fields[currentAnalysis.field]?.parity ??
                  "top",
              }
            : undefined
        }
      />
    </div>
  );
});
