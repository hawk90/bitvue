/**
 * Statistics tab data: frame-type / intra-inter counts as pie slices, size totals, and the QP
 * histogram loaded on demand over IPC.
 */

import { useCallback, useMemo, useState } from "react";
import { getCodecExtendedInfo } from "../../../services/electronBridgeService";
import { frameTypeColor } from "../../../utils/frameType";

export interface FrameRow {
  frame_index: number;
  frame_type: string;
  size: number;
  temporal_id?: number;
  display_order?: number;
  coding_order?: number;
  ref_frames?: number[];
}

export interface PieSlice {
  type: string;
  count: number;
  color: string;
  startAngle: number;
  endAngle: number;
}

// ─── Intra/Inter colour palette ───────────────────────────────────────────────

const INTRA_INTER_COLORS: Record<string, string> = {
  Intra: frameTypeColor("I"),
  "P-Inter": frameTypeColor("P"),
  "B-Inter": frameTypeColor("B"),
};

/** Slices of a pie, most frequent first, each spanning its share of `total` frames. */
function toSlices(
  counts: Record<string, number>,
  total: number,
  color: (type: string) => string,
): PieSlice[] {
  let angle = 0;
  return Object.entries(counts)
    .sort((a, b) => b[1] - a[1])
    .map(([type, count]) => {
      const span = (count / total) * 360;
      const slice: PieSlice = {
        type,
        count,
        color: color(type),
        startAngle: angle,
        endAngle: angle + span,
      };
      angle += span;
      return slice;
    });
}

export function useFrameStatistics(frames: FrameRow[]) {
  const totalFrames = frames.length;

  // Aggregate frame type counts
  const typeCounts = useMemo(
    () =>
      frames.reduce(
        (acc, f) => {
          const t = f.frame_type.toUpperCase();
          acc[t] = (acc[t] || 0) + 1;
          return acc;
        },
        {} as Record<string, number>,
      ),
    [frames],
  );

  // Build pie slices (frame type distribution)
  const pieSlices = useMemo(
    () => toSlices(typeCounts, totalFrames, frameTypeColor),
    [typeCounts, totalFrames],
  );

  // Intra / Inter grouping
  const intraCounts = useMemo(() => {
    const acc: Record<string, number> = {};
    frames.forEach((f) => {
      const t = f.frame_type.toUpperCase();
      let group: string;
      if (["I", "KEY", "IDR", "CRA", "INTRA"].includes(t)) group = "Intra";
      else if (["B", "BI"].includes(t)) group = "B-Inter";
      else group = "P-Inter";
      acc[group] = (acc[group] ?? 0) + 1;
    });
    return acc;
  }, [frames]);

  const intraPieSlices = useMemo(
    () =>
      toSlices(
        intraCounts,
        totalFrames,
        (type) => INTRA_INTER_COLORS[type] ?? frameTypeColor(null),
      ),
    [intraCounts, totalFrames],
  );

  const totalBytes = useMemo(
    () => frames.reduce((s, f) => s + f.size, 0),
    [frames],
  );
  const avgSize = totalFrames > 0 ? totalBytes / totalFrames : 0;
  const maxFrame = useMemo(
    () =>
      frames.length > 0
        ? frames.reduce((a, b) => (a.size > b.size ? a : b))
        : null,
    [frames],
  );
  const minFrame = useMemo(
    () =>
      frames.length > 0
        ? frames.reduce((a, b) => (a.size < b.size ? a : b))
        : null,
    [frames],
  );

  return {
    totalFrames,
    typeCounts,
    pieSlices,
    intraPieSlices,
    totalBytes,
    avgSize,
    maxFrame,
    minFrame,
  };
}

/** QP histogram of frame `frameIndex` (0 if unset), fetched when `load` is called. */
export function useQpHistogram(filePath?: string, frameIndex?: number) {
  const [qpHistogram, setQpHistogram] = useState<
    Array<{ qp: number; count: number }>
  >([]);
  const [qpLoading, setQpLoading] = useState(false);

  const load = useCallback(() => {
    if (!filePath) return;
    setQpLoading(true);
    getCodecExtendedInfo(frameIndex ?? 0)
      .then((info) => setQpHistogram(info.qp_histogram ?? []))
      .catch(console.warn)
      .finally(() => setQpLoading(false));
  }, [filePath, frameIndex]);

  return { qpHistogram, qpLoading, load };
}
