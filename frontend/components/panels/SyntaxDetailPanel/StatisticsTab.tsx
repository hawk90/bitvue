/**
 * Statistics Tab Component
 *
 * Displays frame and stream statistics with SVG charts:
 * - Pie chart: frame type distribution
 * - Pie chart: intra / inter ratio
 * - Bar chart: per-frame sizes (sparkline with current-frame highlight)
 * - QP distribution histogram (on-demand via IPC)
 * - Stream stats table
 *
 * Data: `useFrameStatistics` / `useQpHistogram`; charts: `StatisticsCharts.tsx`.
 */

import React, { memo } from "react";
import { frameTypeColor } from "../../../utils/frameType";
import { BarChart, PieChart, QpChart } from "./StatisticsCharts";
import {
  useFrameStatistics,
  useQpHistogram,
  type FrameRow,
  type PieSlice,
} from "./useFrameStatistics";

// Frame type colours come from the theme (`frameTypeColor`, #707): this tab used to have its own
// table (I light blue, B orange) that disagreed with the filmstrip and timeline.
const frameColor = frameTypeColor;

interface StatisticsTabProps {
  currentFrame: FrameRow | null;
  frames: FrameRow[];
  filePath?: string;
  frameIndex?: number;
}

/** A pie with its legend (type, count, share of all frames). */
function PieSection({
  title,
  slices,
  total,
}: {
  title: string;
  slices: PieSlice[];
  total: number;
}) {
  return (
    <div className="stats-section">
      <div className="stats-header">{title}</div>
      <div className="stats-chart-row">
        <PieChart slices={slices} total={total} size={96} />
        <div className="stats-legend">
          {slices.map((s) => (
            <div key={s.type} className="stats-legend-item">
              <span
                className="stats-legend-dot"
                style={{ background: s.color }}
              />
              <span className="stats-legend-type">{s.type}</span>
              <span className="stats-legend-count">{s.count}</span>
              <span className="stats-legend-pct">
                {((s.count / total) * 100).toFixed(1)}%
              </span>
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}

// ─── Main component ───────────────────────────────────────────────────────────

export const StatisticsTab = memo(function StatisticsTab({
  currentFrame,
  frames,
  filePath,
  frameIndex,
}: StatisticsTabProps) {
  const {
    totalFrames,
    typeCounts,
    pieSlices,
    intraPieSlices,
    totalBytes,
    avgSize,
    maxFrame,
    minFrame,
  } = useFrameStatistics(frames);
  const {
    qpHistogram,
    qpLoading,
    load: handleLoadQp,
  } = useQpHistogram(filePath, frameIndex);

  return (
    <div className="syntax-tab-content stats-tab">
      {/* ── Current frame ── */}
      {currentFrame && (
        <div className="stats-section">
          <div className="stats-header">Current Frame</div>
          <div className="stats-grid">
            <span className="stats-label">Index:</span>
            <span className="stats-value">{currentFrame.frame_index}</span>
            <span className="stats-label">Type:</span>
            <span
              className="stats-value"
              style={{ color: frameColor(currentFrame.frame_type) }}
            >
              {currentFrame.frame_type}
            </span>
            <span className="stats-label">Size:</span>
            <span className="stats-value">
              {(currentFrame.size / 1024).toFixed(2)} KB
            </span>
            {currentFrame.temporal_id !== undefined && (
              <>
                <span className="stats-label">Temporal ID:</span>
                <span className="stats-value">{currentFrame.temporal_id}</span>
              </>
            )}
            {currentFrame.display_order !== undefined && (
              <>
                <span className="stats-label">Display Order:</span>
                <span className="stats-value">
                  {currentFrame.display_order}
                </span>
              </>
            )}
            {currentFrame.coding_order !== undefined && (
              <>
                <span className="stats-label">Coding Order:</span>
                <span className="stats-value">{currentFrame.coding_order}</span>
              </>
            )}
            {currentFrame.ref_frames !== undefined &&
              currentFrame.ref_frames.length > 0 && (
                <>
                  <span className="stats-label">References:</span>
                  <span className="stats-value">
                    {currentFrame.ref_frames.length}
                  </span>
                </>
              )}
          </div>
        </div>
      )}

      {/* ── Frame type distribution ── */}
      {totalFrames > 0 && (
        <PieSection
          title="Frame Type Distribution"
          slices={pieSlices}
          total={totalFrames}
        />
      )}

      {/* ── Intra / Inter ratio ── */}
      {totalFrames > 0 && intraPieSlices.length > 0 && (
        <PieSection
          title="Intra / Inter Ratio"
          slices={intraPieSlices}
          total={totalFrames}
        />
      )}

      {/* ── Frame sizes sparkline ── */}
      {totalFrames > 0 && (
        <div className="stats-section">
          <div className="stats-header">Frame Sizes</div>
          <div className="stats-chart-bar">
            <BarChart
              frames={frames}
              currentFrameIndex={currentFrame?.frame_index ?? -1}
              height={54}
            />
          </div>
          <div className="stats-chart-labels">
            <span>0</span>
            <span>{totalFrames - 1}</span>
          </div>
        </div>
      )}

      {/* ── QP Distribution ── */}
      {filePath && (
        <div className="stats-section">
          <div className="stats-header">
            QP Distribution
            <button
              className="stats-qp-btn"
              onClick={handleLoadQp}
              disabled={qpLoading}
              style={{ marginLeft: 8, fontSize: 10, padding: "1px 6px" }}
            >
              {qpLoading ? "…" : qpHistogram.length > 0 ? "⟳" : "Load"}
            </button>
          </div>
          {qpHistogram.length > 0 && (
            <>
              <div className="stats-chart-bar">
                <QpChart histogram={qpHistogram} height={54} />
              </div>
              <div className="stats-chart-labels">
                <span>QP {qpHistogram[0]?.qp ?? 0}</span>
                <span>QP {qpHistogram[qpHistogram.length - 1]?.qp ?? 51}</span>
              </div>
            </>
          )}
          {qpHistogram.length === 0 && !qpLoading && (
            <div className="stats-chart-empty">
              Press Load to compute QP distribution
            </div>
          )}
        </div>
      )}

      {/* ── Stream statistics ── */}
      <div className="stats-section">
        <div className="stats-header">Stream Statistics</div>
        <div className="stats-grid">
          <span className="stats-label">Total Frames:</span>
          <span className="stats-value">{totalFrames}</span>
          <span className="stats-label">Total Size:</span>
          <span className="stats-value">
            {totalBytes >= 1024 * 1024
              ? `${(totalBytes / 1024 / 1024).toFixed(2)} MB`
              : `${(totalBytes / 1024).toFixed(2)} KB`}
          </span>
          <span className="stats-label">Avg Size:</span>
          <span className="stats-value">{(avgSize / 1024).toFixed(2)} KB</span>
          {maxFrame && (
            <>
              <span className="stats-label">Max Frame:</span>
              <span className="stats-value">
                #{maxFrame.frame_index} ({(maxFrame.size / 1024).toFixed(2)} KB)
              </span>
            </>
          )}
          {minFrame && (
            <>
              <span className="stats-label">Min Frame:</span>
              <span className="stats-value">
                #{minFrame.frame_index} ({(minFrame.size / 1024).toFixed(2)} KB)
              </span>
            </>
          )}
          {Object.entries(typeCounts)
            .sort((a, b) => b[1] - a[1])
            .map(([type, count]) => (
              <React.Fragment key={type}>
                <span className="stats-label">{type} Frames:</span>
                <span
                  className="stats-value"
                  style={{ color: frameColor(type) }}
                >
                  {count}
                </span>
              </React.Fragment>
            ))}
        </div>
      </div>
    </div>
  );
});
