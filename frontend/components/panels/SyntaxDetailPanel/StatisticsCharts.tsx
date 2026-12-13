/**
 * SVG charts of the Statistics tab: frame-type pie, frame-size sparkline, QP histogram.
 */

import { memo, useMemo } from "react";
import { frameTypeColor } from "../../../utils/frameType";
import type { FrameRow, PieSlice } from "./useFrameStatistics";

const frameColor = frameTypeColor;

// ─── QP colour helper ─────────────────────────────────────────────────────────

function qpColor(qp: number, qpMax = 51): string {
  const t = Math.min(1, qp / qpMax);
  return `rgb(${Math.round(t * 220)}, ${Math.round((1 - Math.abs(t - 0.5) * 2) * 140)}, ${Math.round((1 - t) * 220)})`;
}

// ─── Pie chart ────────────────────────────────────────────────────────────────

function polarToCartesian(
  cx: number,
  cy: number,
  r: number,
  angleDeg: number,
): [number, number] {
  const rad = ((angleDeg - 90) * Math.PI) / 180;
  return [cx + r * Math.cos(rad), cy + r * Math.sin(rad)];
}

function describeArc(
  cx: number,
  cy: number,
  r: number,
  startAngle: number,
  endAngle: number,
): string {
  const [sx, sy] = polarToCartesian(cx, cy, r, startAngle);
  const [ex, ey] = polarToCartesian(cx, cy, r, endAngle);
  const largeArc = endAngle - startAngle > 180 ? 1 : 0;
  return `M ${cx} ${cy} L ${sx} ${sy} A ${r} ${r} 0 ${largeArc} 1 ${ex} ${ey} Z`;
}

interface PieChartProps {
  slices: PieSlice[];
  total: number;
  size?: number;
}

export const PieChart = memo(function PieChart({
  slices,
  total,
  size = 100,
}: PieChartProps) {
  const cx = size / 2;
  const cy = size / 2;
  const r = size / 2 - 4;

  if (total === 0) {
    return (
      <svg width={size} height={size} viewBox={`0 0 ${size} ${size}`}>
        <circle
          cx={cx}
          cy={cy}
          r={r}
          fill="none"
          stroke="#444"
          strokeWidth={1}
        />
        <text x={cx} y={cy + 4} textAnchor="middle" fontSize={9} fill="#888">
          No data
        </text>
      </svg>
    );
  }

  // Single-type: draw a full circle
  if (slices.length === 1) {
    return (
      <svg width={size} height={size} viewBox={`0 0 ${size} ${size}`}>
        <circle cx={cx} cy={cy} r={r} style={{ fill: slices[0].color }} />
      </svg>
    );
  }

  return (
    <svg width={size} height={size} viewBox={`0 0 ${size} ${size}`}>
      {slices.map((s) => (
        <path
          key={s.type}
          d={describeArc(cx, cy, r, s.startAngle, s.endAngle)}
          style={{ fill: s.color }}
          stroke="var(--bg-app)"
          strokeWidth={1}
        >
          <title>
            {s.type}: {s.count} ({((s.count / total) * 100).toFixed(1)}%)
          </title>
        </path>
      ))}
    </svg>
  );
});

// ─── Bar chart (frame-size sparkline) ────────────────────────────────────────

interface BarChartProps {
  frames: FrameRow[];
  currentFrameIndex: number;
  height?: number;
}

export const BarChart = memo(function BarChart({
  frames,
  currentFrameIndex,
  height = 52,
}: BarChartProps) {
  const maxSize = useMemo(
    () => Math.max(...frames.map((f) => f.size), 1),
    [frames],
  );

  if (frames.length === 0) {
    return <div className="stats-chart-empty">No frame data</div>;
  }

  const barW = Math.max(1, Math.min(8, Math.floor(240 / frames.length)));
  const gap = barW > 2 ? 1 : 0;
  const svgW = frames.length * (barW + gap);
  const usableH = height - 2;

  return (
    <svg
      width="100%"
      height={height}
      viewBox={`0 0 ${svgW} ${height}`}
      preserveAspectRatio="none"
      style={{ display: "block" }}
    >
      {frames.map((f, i) => {
        const barH = Math.max(1, (f.size / maxSize) * usableH);
        const x = i * (barW + gap);
        const y = height - barH;
        const isCurrent = i === currentFrameIndex;
        const color = isCurrent
          ? "var(--text-bright)"
          : frameColor(f.frame_type);
        return (
          <rect
            key={i}
            x={x}
            y={y}
            width={barW}
            height={barH}
            style={{ fill: color }}
            opacity={isCurrent ? 1 : 0.75}
          >
            <title>
              #{f.frame_index} {f.frame_type} — {(f.size / 1024).toFixed(2)} KB
            </title>
          </rect>
        );
      })}
    </svg>
  );
});

// ─── QP histogram bar chart ───────────────────────────────────────────────────

interface QpChartProps {
  histogram: Array<{ qp: number; count: number }>;
  height?: number;
}

export const QpChart = memo(function QpChart({
  histogram,
  height = 56,
}: QpChartProps) {
  if (histogram.length === 0)
    return <div className="stats-chart-empty">No QP data</div>;
  const maxCount = Math.max(...histogram.map((b) => b.count), 1);
  const qpMax = Math.max(...histogram.map((b) => b.qp), 51);
  const svgW = Math.max(histogram.length * 4, 200);
  return (
    <svg
      width="100%"
      height={height}
      viewBox={`0 0 ${svgW} ${height}`}
      preserveAspectRatio="none"
      style={{ display: "block" }}
    >
      {histogram.map((b, i) => {
        const barH = Math.max(1, (b.count / maxCount) * (height - 2));
        const barW = Math.max(1, Math.floor(svgW / histogram.length) - 1);
        return (
          <rect
            key={i}
            x={i * (barW + 1)}
            y={height - barH}
            width={barW}
            height={barH}
            fill={qpColor(b.qp, qpMax)}
            opacity={0.85}
          >
            <title>
              QP {b.qp}: {b.count} frames
            </title>
          </rect>
        );
      })}
    </svg>
  );
});
