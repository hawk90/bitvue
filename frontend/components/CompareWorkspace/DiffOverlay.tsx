/**
 * Diff Overlay - Difference visualization for A/B compare
 *
 * Real per-pixel A/B diff heatmap (`bitvue_engine::diff_heatmap`, via the `get_diff_frame`
 * sidecar command -- docs/DEVELOPMENT_PHASES.md Phase 7.5), with the same QP-delta / frame-size
 * graceful-degrade fallback chain as before for when a compare workspace isn't ready (no
 * `create_compare_workspace` call yet) or the streams' resolutions don't exactly match.
 *
 * `frameA`/`frameB` are the frames the two players show, and both indices go to the sidecar: the
 * map compares exactly that pair (#714). It used to pass only A's index and let the sidecar pick
 * the PTS-aligned B frame, so with Sync Off the map compared A with a frame not on screen (the
 * same clip as A and B gave an all-zero map for two different pictures).
 */

import { memo, useMemo } from "react";
import { type FrameInfo } from "../../types/video";
import {
  getDiffFrame,
  type DiffHeatmapResult,
  type DiffMode,
} from "../../services/electronBridgeService";
import { useBridgeQuery } from "../../hooks/useBridgeQuery";
import {
  diffColor,
  diffLegendStops,
  formatDiffValue,
} from "../../utils/diffColor";
import "./DiffOverlay.css";

interface DiffOverlayProps {
  frameA: FrameInfo;
  frameB: FrameInfo;
  mode: DiffMode;
}

function DiffOverlay({ frameA, frameB, mode }: DiffOverlayProps) {
  // Real A/B diff heatmap from the engine for the displayed pair.
  // A failed call (e.g. no compare workspace yet) resolves to null so the QP/size fallbacks apply.
  const { data: diffFrame } = useBridgeQuery<DiffHeatmapResult | null>(
    () =>
      getDiffFrame(frameA.frame_index, mode, frameB.frame_index).catch(
        () => null,
      ),
    [frameA.frame_index, frameB.frame_index, mode],
  );

  // Build block-level delta grid: prefer the real diff heatmap → QP grid → size approx
  const diffBlocks = useMemo(() => {
    // 1. Real per-pixel A/B diff heatmap (half-res, one block per heatmap cell).
    if (diffFrame && diffFrame.values.length > 0) {
      const { heatmap_width: gridW, heatmap_height: gridH, values } = diffFrame;
      const maxDelta = Math.max(
        Math.abs(diffFrame.min_value),
        Math.abs(diffFrame.max_value),
        1,
      );
      const deltas: {
        x: number;
        y: number;
        w: number;
        h: number;
        delta: number;
      }[] = [];
      for (let row = 0; row < gridH; row++) {
        for (let col = 0; col < gridW; col++) {
          deltas.push({
            x: col,
            y: row,
            w: 1,
            h: 1,
            delta: values[row * gridW + col] ?? 0,
          });
        }
      }
      return {
        blocks: deltas,
        maxDelta,
        totalW: gridW,
        totalH: gridH,
        source: "pixel" as const,
      };
    }

    // 2. QP grid delta
    const qpA = frameA.qp_grid;
    const qpB = frameB.qp_grid;

    if (qpA && qpB && qpA.qp.length > 0 && qpB.qp.length > 0) {
      const gridW = Math.min(qpA.grid_w, qpB.grid_w);
      const gridH = Math.min(qpA.grid_h, qpB.grid_h);
      const blockW = qpA.block_w;
      const blockH = qpA.block_h;

      const deltas: {
        x: number;
        y: number;
        w: number;
        h: number;
        delta: number;
      }[] = [];
      let maxDelta = 0;

      for (let row = 0; row < gridH; row++) {
        for (let col = 0; col < gridW; col++) {
          const idxA = row * qpA.grid_w + col;
          const idxB = row * qpB.grid_w + col;
          const qpValA = qpA.qp[idxA] ?? -1;
          const qpValB = qpB.qp[idxB] ?? -1;
          if (qpValA < 0 || qpValB < 0) continue;
          const delta = qpValB - qpValA;
          if (Math.abs(delta) > maxDelta) maxDelta = Math.abs(delta);
          deltas.push({
            x: col * blockW,
            y: row * blockH,
            w: blockW,
            h: blockH,
            delta,
          });
        }
      }

      const totalW = gridW * blockW;
      const totalH = gridH * blockH;
      return {
        blocks: deltas,
        maxDelta,
        totalW,
        totalH,
        source: "qp" as const,
      };
    }

    // 3. Fallback: single-block size diff approximation
    const sizeDiff = Math.abs(frameB.size - frameA.size);
    const maxSize = Math.max(frameA.size, frameB.size, 1);
    const relDiff = sizeDiff / maxSize;
    return {
      blocks: [{ x: 0, y: 0, w: 320, h: 180, delta: relDiff * 51 }],
      maxDelta: 51,
      totalW: 320,
      totalH: 180,
      source: "size" as const,
    };
  }, [frameA, frameB, diffFrame]);

  const svgBlocks = useMemo(() => {
    const { blocks, maxDelta } = diffBlocks;
    return blocks.map((b, i) => (
      <rect
        key={i}
        x={b.x}
        y={b.y}
        width={b.w}
        height={b.h}
        fill={diffColor(b.delta, maxDelta)}
        stroke="none"
      />
    ));
  }, [diffBlocks]);

  const legendStops = useMemo(
    () => diffLegendStops(diffBlocks.maxDelta),
    [diffBlocks.maxDelta],
  );

  const sourceLabel =
    diffBlocks.source === "pixel"
      ? "real diff heatmap"
      : diffBlocks.source === "qp"
        ? "QP delta"
        : "size approx";
  const header =
    mode === "signed"
      ? `Subtraction Map (${sourceLabel})`
      : `Temperature Map (${sourceLabel})`;

  return (
    <div className="diff-overlay">
      <div className="diff-header">
        <span>{header}</span>
        <span className="diff-pair-note" data-testid="diff-pair">
          A {frameA.frame_index} vs B {frameB.frame_index}
        </span>
        {diffBlocks.source === "size" && (
          <span className="diff-approx-note">Size-based approximation</span>
        )}
        {diffBlocks.source === "pixel" && (
          <span className="diff-approx-note diff-pixel-note">
            Pixel-accurate
          </span>
        )}
        {diffFrame && (
          <span className="diff-psnr-note">
            min: {diffFrame.min_value.toFixed(1)} &nbsp; max:{" "}
            {diffFrame.max_value.toFixed(1)}
          </span>
        )}
        {/* Stops from the map's own colour function, over the map's background (#715). The map
            colours |difference|, so the Subtraction map's legend is the magnitude too. */}
        <span
          className="diff-legend"
          role="list"
          aria-label={`Colour scale, |difference| 0 to ${formatDiffValue(diffBlocks.maxDelta, diffBlocks.maxDelta)}`}
        >
          {mode === "signed" && (
            <span className="diff-legend-caption">|Δ|</span>
          )}
          {legendStops.map((stop) => (
            <span key={stop.value} className="diff-legend-stop" role="listitem">
              <span className="diff-legend-swatch">
                <span
                  className="diff-legend-fill"
                  data-testid="diff-legend-swatch"
                  style={{ backgroundColor: stop.color }}
                />
              </span>
              {formatDiffValue(stop.value, diffBlocks.maxDelta)}
            </span>
          ))}
        </span>
      </div>
      <div className="diff-canvas">
        <svg
          viewBox={`0 0 ${diffBlocks.totalW} ${diffBlocks.totalH}`}
          preserveAspectRatio="xMidYMid meet"
          style={{ width: "100%", height: "100%", display: "block" }}
        >
          {svgBlocks}
        </svg>
      </div>
    </div>
  );
}

export default memo(DiffOverlay);
