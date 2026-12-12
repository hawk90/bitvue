/**
 * Stream Player - Single stream player for compare view
 *
 * Displays a single video stream with frame navigation.
 */

import { memo, useCallback, useMemo, useRef, useState } from "react";
import {
  type FrameInfo,
  AlignmentQuality,
  getFrameTypeColorClass,
} from "../../types/video";
import { VideoCanvas } from "../panels/YuvViewerPanel/VideoCanvas";
import { FrameNavigationControls } from "../panels/YuvViewerPanel/FrameNavigationControls";
import {
  getDecodedFrameYuv,
  bridgeYuvToFrame,
} from "../../services/electronBridgeService";
import { useBridgeQuery } from "../../hooks/useBridgeQuery";
import { formatFramePosition } from "../../utils/frameNumber";
import { isOffAlignment } from "../../utils/comparePair";
import { useFitZoom } from "../../hooks/useFitZoom";
import "./StreamPlayer.css";

const NO_PAN = { x: 0, y: 0 };

interface StreamPlayerProps {
  frames: FrameInfo[];
  currentFrame: number;
  onFrameChange: (index: number) => void;
  streamLabel: "A" | "B";
  alignedFrame?: number | null;
  alignmentQuality?: AlignmentQuality;
}

function StreamPlayer({
  frames,
  currentFrame,
  onFrameChange,
  streamLabel,
  alignedFrame,
  alignmentQuality,
}: StreamPlayerProps) {
  const currentFrameData = frames[currentFrame] || null;
  // A failure, or a frame that does not exist, leaves no decoded frame.
  const { data: yuvFrame } = useBridgeQuery(
    async (signal) => {
      const data = await getDecodedFrameYuv(streamLabel, currentFrame);
      return signal.aborted ? null : bridgeYuvToFrame(data);
    },
    [currentFrame, currentFrameData, streamLabel],
    { enabled: !!currentFrameData },
  );

  // Memoize alignment color function - it's recreated on every render otherwise
  const getAlignmentColor = useMemo(
    () =>
      (quality?: AlignmentQuality): string => {
        switch (quality) {
          case AlignmentQuality.Exact:
            return "var(--color-success)";
          case AlignmentQuality.Nearest:
            return "var(--color-warning)";
          case AlignmentQuality.Gap:
            return "var(--color-error)";
          default:
            return "var(--text-secondary)";
        }
      },
    [],
  );

  const noop = useCallback(() => {}, []);

  // Each compare player fits its picture to its own area, like the main player's default (#952):
  // at a fixed 100% a third (diff) column at 900x600 left each player narrower than the picture
  // and cut both sides (#969). The compare view has no zoom controls, so it always fits. The size
  // fallback matches VideoCanvas's logical canvas size.
  const canvasContainerRef = useRef<HTMLDivElement>(null);
  const [zoom, setZoom] = useState(1);
  useFitZoom({
    containerRef: canvasContainerRef,
    frameWidth: yuvFrame?.width ?? 640,
    frameHeight: yuvFrame?.height ?? 360,
    active: currentFrameData !== null,
    onFit: setZoom,
  });

  return (
    <div className={`stream-player stream-${streamLabel.toLowerCase()}`}>
      {/* Frame display */}
      <div className="player-viewport">
        {currentFrameData ? (
          <VideoCanvas
            frameImage={null}
            currentFrameIndex={currentFrame}
            currentFrame={currentFrameData}
            currentMode="overview"
            zoom={zoom}
            pan={NO_PAN}
            onWheel={noop}
            onMouseDown={noop}
            onMouseMove={noop}
            onMouseUp={noop}
            isDragging={false}
            containerRef={canvasContainerRef}
            yuvData={yuvFrame ?? undefined}
          />
        ) : (
          <div className="player-placeholder">
            <span>No frame data</span>
          </div>
        )}

        {/* Alignment indicator for stream B. The quality describes the PTS-aligned B frame for
            A's current frame; when B shows another frame (Sync Off, or B moved), say so instead
            of an EXACT badge over a picture that is not the aligned one (#714). */}
        {streamLabel === "B" && isOffAlignment(alignedFrame, currentFrame) && (
          <div
            className="alignment-indicator"
            style={{ borderColor: getAlignmentColor(undefined) }}
            title={`B shows frame ${currentFrame}; the PTS-aligned B frame for A is ${alignedFrame}`}
          >
            Aligned B: {alignedFrame}
          </div>
        )}
        {streamLabel === "B" &&
          alignmentQuality !== undefined &&
          !isOffAlignment(alignedFrame, currentFrame) && (
            <div
              className="alignment-indicator"
              style={{ borderColor: getAlignmentColor(alignmentQuality) }}
              title={`Alignment: ${alignmentQuality}`}
            >
              <span
                className="alignment-dot"
                style={{ backgroundColor: getAlignmentColor(alignmentQuality) }}
              />
              {alignmentQuality}
            </div>
          )}

        {/* Frame info overlay */}
        {currentFrameData && (
          <div className="frame-overlay">
            <span className="frame-number">
              {streamLabel}: {formatFramePosition(currentFrame, frames.length)}
            </span>
            {currentFrameData.frame_type && (
              <span
                className={`frame-type ${getFrameTypeColorClass(currentFrameData.frame_type)}`}
              >
                {currentFrameData.frame_type}
              </span>
            )}
            {currentFrameData.size && (
              <span className="frame-size">
                {(currentFrameData.size / 1024).toFixed(1)} KB
              </span>
            )}
          </div>
        )}
      </div>

      {/* Frame navigation */}
      <div className="player-controls">
        <FrameNavigationControls
          currentFrameIndex={currentFrame}
          totalFrames={frames.length}
          onFirstFrame={() => onFrameChange(0)}
          onPrevFrame={() => onFrameChange(Math.max(0, currentFrame - 1))}
          onNextFrame={() =>
            onFrameChange(Math.min(frames.length - 1, currentFrame + 1))
          }
          onLastFrame={() => onFrameChange(frames.length - 1)}
          onFrameChange={onFrameChange}
        />
      </div>
    </div>
  );
}

export default memo(StreamPlayer);
