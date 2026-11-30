/**
 * Bitrate Graph Panel
 *
 * Displays frame sizes and running bitrate over time.
 * Data is loaded from the currently open stream via the bridge's get_frames_chunk.
 */

import { useState, useMemo, useRef, useEffect } from "react";
import { memo } from "react";
import { useGraphFrames } from "../../hooks/useGraphFrames";
import type { GraphFrame } from "../../services/electronBridgeService";
import {
  axisTickPositions,
  formatAxisTick,
  orderFramesForAxis,
} from "../../utils/bitrateAxis";
import {
  QP_AXIS_TICKS,
  QP_MAX,
  hasAnyQp,
  qpSegments,
  segmentPath,
} from "../../utils/bitrateQp";
import "./BitrateGraphPanel.css";

const FRAME_TYPE_COLORS: Record<string, string> = {
  I: "#3b82f6",
  KEY: "#3b82f6",
  P: "#10b981",
  INTER: "#10b981",
  B: "#f59e0b",
  SKIP: "#6b7280",
  UNKNOWN: "#9ca3af",
};

const AXIS_TICK_PX = 44;

function maxAxisTicks(width: number): number {
  if (!(width > 0)) return 5;
  return Math.min(5, Math.max(2, Math.floor(width / AXIS_TICK_PX)));
}

function getFrameColor(frameType: string): string {
  return FRAME_TYPE_COLORS[frameType] ?? FRAME_TYPE_COLORS.UNKNOWN;
}

interface BitrateGraphPanelProps {
  /** The open stream's frames when the caller already has them (App passes `FrameDataContext`'s).
   *  Omitted: the panel fetches them itself through `useGraphFrames`. */
  frames?: GraphFrame[];
  /** Frames per second; when known the x axis is labelled in seconds, else in frame numbers. */
  frameRate?: number | null;
}

// Mounted in App.tsx as the "Bitrate" bottom-row tab (`BitrateGraphPanelFromContext`). Without
// `frames` it reads the sidecar's `get_frames_chunk` through `useGraphFrames`; before the stream
// is indexed (or for a codec the indexer skips) the list is empty and the panel shows "No stream
// loaded".
export const BitrateGraphPanel = memo(function BitrateGraphPanel({
  frames: providedFrames,
  frameRate,
}: BitrateGraphPanelProps = {}) {
  const {
    frames: loadedFrames,
    loading,
    error,
    reload: loadFrames,
    canReload,
  } = useGraphFrames(providedFrames);
  // Bars are drawn along the time axis: display (PTS) order when every frame has its own PTS.
  const { frames, order } = useMemo(
    () => orderFramesForAxis(loadedFrames),
    [loadedFrames],
  );
  const [hoveredIdx, setHoveredIdx] = useState<number | null>(null);
  const [viewMode, setViewMode] = useState<"size" | "bitrate">("size");
  // QP is an overlay on the bars (#635), not a view mode: it composes with Frame Size/Smoothed.
  const [showQp, setShowQp] = useState(false);
  // Time-axis labels that fit the plot: ~44px each, so the ~190px bottom-row panel gets 3, not 5
  // overlapping ones. 0 = not measured (jsdom) -> the default count.
  const axisRef = useRef<HTMLDivElement>(null);
  const [axisWidth, setAxisWidth] = useState(0);
  useEffect(() => {
    const el = axisRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver((entries) =>
      setAxisWidth(entries[0].contentRect.width),
    );
    observer.observe(el);
    return () => observer.disconnect();
    // the axis element only exists once frames are shown (not while loading/error/empty)
  }, [loading, error, loadedFrames.length]);

  // Compute running average bitrate (bytes per frame, smoothed over 10 frames)
  const smoothedSizes = useMemo(() => {
    if (frames.length === 0) return [];
    const window = 10;
    return frames.map((_, i) => {
      const start = Math.max(0, i - window);
      const end = Math.min(frames.length, i + window + 1);
      const sum = frames.slice(start, end).reduce((acc, f) => acc + f.size, 0);
      return sum / (end - start);
    });
  }, [frames]);

  // AV1 base_q_idx is 0-255; only offered when the stream has any (a repeated frame has none).
  const hasQp = useMemo(() => hasAnyQp(frames), [frames]);

  const maxSize = useMemo(
    () => Math.max(...frames.map((f) => f.size), 1),
    [frames],
  );

  const totalSize = useMemo(
    () => frames.reduce((acc, f) => acc + f.size, 0),
    [frames],
  );

  const avgSize = frames.length > 0 ? totalSize / frames.length : 0;

  const iFrameCount = frames.filter(
    (f) => f.frame_type === "I" || f.frame_type === "KEY",
  ).length;
  const pFrameCount = frames.filter(
    (f) => f.frame_type === "P" || f.frame_type === "INTER",
  ).length;
  const bFrameCount = frames.filter((f) => f.frame_type === "B").length;

  const displayFrames = frames.slice(0, 500); // cap render to 500 bars
  const qpOn = hasQp && showQp;
  const qpPaths = useMemo(
    () => (qpOn ? qpSegments(displayFrames).map(segmentPath) : []),
    // eslint-disable-next-line react-hooks/exhaustive-deps -- displayFrames is derived from frames
    [qpOn, frames],
  );

  if (loading) {
    return (
      <div className="bitrate-panel">
        <div className="bitrate-loading">Loading frame data...</div>
      </div>
    );
  }

  if (error) {
    return (
      <div className="bitrate-panel">
        <div className="bitrate-error">{error}</div>
        <button className="bitrate-reload-btn" onClick={loadFrames}>
          Retry
        </button>
      </div>
    );
  }

  if (frames.length === 0) {
    return (
      <div className="bitrate-panel">
        <div className="bitrate-empty">No stream loaded</div>
      </div>
    );
  }

  return (
    <div className="bitrate-panel">
      <div className="bitrate-header">
        <h3>Bitrate Graph</h3>
        <div className="bitrate-controls">
          <button
            className={`bitrate-mode-btn${viewMode === "size" ? " active" : ""}`}
            onClick={() => setViewMode("size")}
          >
            Frame Size
          </button>
          <button
            className={`bitrate-mode-btn${viewMode === "bitrate" ? " active" : ""}`}
            onClick={() => setViewMode("bitrate")}
          >
            Smoothed
          </button>
          {hasQp && (
            <button
              className={`bitrate-mode-btn${showQp ? " active" : ""}`}
              onClick={() => setShowQp((v) => !v)}
              aria-pressed={showQp}
              title="Overlay AV1 base_q_idx per frame (0-255, right axis)"
            >
              QP
            </button>
          )}
          {canReload && (
            <button className="bitrate-reload-btn" onClick={loadFrames}>
              Reload
            </button>
          )}
        </div>
      </div>

      {/* Stats Row */}
      <div className="bitrate-stats">
        <div className="bitrate-stat">
          <span className="stat-label">Frames</span>
          <span className="stat-value">{frames.length}</span>
        </div>
        <div className="bitrate-stat">
          <span className="stat-label">Total</span>
          <span className="stat-value">{(totalSize / 1024).toFixed(0)} KB</span>
        </div>
        <div className="bitrate-stat">
          <span className="stat-label">Avg</span>
          <span className="stat-value">{(avgSize / 1024).toFixed(1)} KB</span>
        </div>
        <div className="bitrate-stat" style={{ color: "#3b82f6" }}>
          <span className="stat-label">I</span>
          <span className="stat-value">{iFrameCount}</span>
        </div>
        <div className="bitrate-stat" style={{ color: "#10b981" }}>
          <span className="stat-label">P</span>
          <span className="stat-value">{pFrameCount}</span>
        </div>
        <div className="bitrate-stat" style={{ color: "#f59e0b" }}>
          <span className="stat-label">B</span>
          <span className="stat-value">{bFrameCount}</span>
        </div>
      </div>

      {/* Bar Chart */}
      <div className="bitrate-chart-container">
        <div className="bitrate-chart-row">
          <div className="bitrate-plot">
            <div className="bitrate-chart">
              {displayFrames.map((frame, i) => {
                const h =
                  viewMode === "size"
                    ? (frame.size / maxSize) * 100
                    : (smoothedSizes[i] / maxSize) * 100;
                const color = getFrameColor(frame.frame_type);
                const isHovered = hoveredIdx === i;
                return (
                  <div
                    key={i}
                    className={`bitrate-bar${isHovered ? " hovered" : ""}`}
                    style={{
                      height: `${Math.max(h, 1)}%`,
                      backgroundColor: color,
                    }}
                    onMouseEnter={() => setHoveredIdx(i)}
                    onMouseLeave={() => setHoveredIdx(null)}
                  />
                );
              })}
            </div>
            {qpOn && (
              <svg
                className="bitrate-qp-overlay"
                data-testid="qp-overlay"
                viewBox={`0 0 ${displayFrames.length} ${QP_MAX}`}
                preserveAspectRatio="none"
                aria-hidden="true"
              >
                {qpPaths.map((d, i) => (
                  <path key={i} className="bitrate-qp-line" d={d} />
                ))}
              </svg>
            )}
          </div>
          {qpOn && (
            <div className="bitrate-qp-axis" aria-label="QP axis">
              {QP_AXIS_TICKS.map((v) => (
                <span
                  key={v}
                  className="bitrate-qp-tick"
                  style={
                    v === QP_MAX
                      ? { top: 0 }
                      : { bottom: `${(v / QP_MAX) * 100}%` }
                  }
                  data-pos={v === 0 ? "bottom" : v === QP_MAX ? "top" : "mid"}
                >
                  {v}
                </span>
              ))}
            </div>
          )}
        </div>
        <div
          className={`bitrate-axis${qpOn ? " with-qp" : ""}`}
          aria-label="Time axis"
          ref={axisRef}
        >
          {axisTickPositions(displayFrames.length, maxAxisTicks(axisWidth)).map(
            (pos) => (
              <span
                key={pos}
                className="bitrate-axis-tick"
                style={{
                  left: `${displayFrames.length > 1 ? (pos / (displayFrames.length - 1)) * 100 : 0}%`,
                }}
              >
                {formatAxisTick(pos, frameRate)}
              </span>
            ),
          )}
        </div>
        <div className="bitrate-axis-caption">
          {order === "display"
            ? "Display order (by PTS)"
            : "Decode order (PTS missing or repeated)"}
        </div>
        {frames.length > 500 && (
          <div className="bitrate-truncated">
            Showing first 500 of {frames.length} frames
          </div>
        )}
      </div>

      {/* Tooltip */}
      {hoveredIdx !== null && displayFrames[hoveredIdx] && (
        <div className="bitrate-tooltip">
          <span>
            Frame {displayFrames[hoveredIdx].frame_index} (
            {displayFrames[hoveredIdx].frame_type})
          </span>
          <span>{(displayFrames[hoveredIdx].size / 1024).toFixed(2)} KB</span>
          {typeof displayFrames[hoveredIdx].qp === "number" && (
            <span>base_q_idx: {displayFrames[hoveredIdx].qp}</span>
          )}
          {displayFrames[hoveredIdx].pts !== null && (
            <span>PTS: {displayFrames[hoveredIdx].pts}</span>
          )}
        </div>
      )}

      {/* Legend */}
      <div className="bitrate-legend">
        {qpOn && (
          <div className="bitrate-legend-item">
            <div className="bitrate-legend-line" />
            <span>QP (right axis)</span>
          </div>
        )}
        {Object.entries(FRAME_TYPE_COLORS)
          .filter(([k]) => !["INTER", "KEY", "UNKNOWN"].includes(k))
          .map(([type, color]) => (
            <div key={type} className="bitrate-legend-item">
              <div
                className="bitrate-legend-swatch"
                style={{ backgroundColor: color }}
              />
              <span>{type}</span>
            </div>
          ))}
      </div>
    </div>
  );
});
