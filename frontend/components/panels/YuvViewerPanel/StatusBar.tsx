/**
 * Status Bar Component
 *
 * Displays frame info, zoom level, current mode, and playback status
 */

import { memo } from "react";
import type { VisualizationMode } from "../../../contexts/ModeContext";
import {
  type CodecModeEntry,
  resolveModeEntry,
} from "../../../utils/codecModeRegistry";
import type { AnalysisProvenance } from "../../../types/video";
import { formatFramePosition } from "../../../utils/frameNumber";

interface StatusBarProps {
  currentFrameIndex: number;
  totalFrames: number;
  currentMode: VisualizationMode;
  zoom: number;
  isPlaying: boolean;
  playbackSpeed: number;
  /** Injected from YuvViewerPanel — same codec-aware list ModeSelector uses, so the label/
   *  shortcut shown here always matches what's actually selected. The old `MODES` import (a
   *  single hardcoded, non-per-codec list from before `codecModeRegistry.ts` existed) fell out
   *  of sync with per-codec F-key assignments -- e.g. AV1's F6 (cdef-filter) and F9 (film-grain)
   *  have no entry in that list at all, silently showing "overview ()" instead. */
  availableModes: CodecModeEntry[];
  /** How far the current frame's analysis (overlays, grids) can be trusted; omitted until it has
   *  loaded or for codecs that do not report it. */
  analysisProvenance?: AnalysisProvenance;
  /** H.264 frame of two field pictures: which field the overlays show. */
  analysisField?: { index: number; count: number; parity: "top" | "bottom" };
}

/** What the status bar says about a frame whose decode failed the spec's own checks (#549). A
 *  `verified` frame gets no notice: it passed them, which is not proof its analysis is right
 *  (#871, see `AnalysisProvenance`). */
export const ANALYSIS_NOTICES: Record<
  Exclude<AnalysisProvenance, "verified">,
  { label: string; detail: string }
> = {
  unverified: {
    label: "Analysis unverified",
    detail:
      "Decoding of this frame stopped early, or its coded data (AV1 tiles, H.264 slices) did not end where the spec says it must, so its overlays and block data may be incomplete or wrong; blocks that were not read show no data.",
  },
  scaffold: {
    label: "No analysis data",
    detail:
      "Nothing of this frame was decoded (for example an H.264 MBAFF frame, which the analysis does not read yet), so there are no overlays or block data for it.",
  },
};

export const StatusBar = memo(function StatusBar({
  currentFrameIndex,
  totalFrames,
  currentMode,
  zoom,
  isPlaying,
  playbackSpeed,
  availableModes,
  analysisProvenance,
  analysisField,
}: StatusBarProps) {
  const notice =
    analysisProvenance && analysisProvenance !== "verified"
      ? ANALYSIS_NOTICES[analysisProvenance]
      : null;
  // Legacy modes from the Mode menu (Residuals, AV1 Features) are named too, without an F-key,
  // instead of `overview ()` (#979).
  const currentModeData = resolveModeEntry(currentMode, availableModes);
  const modeName = currentModeData?.label.toLowerCase() ?? "overview";

  // Format playback speed - show decimals for values less than 1
  const formattedSpeed = Number.isInteger(playbackSpeed)
    ? playbackSpeed.toString()
    : playbackSpeed.toFixed(2);

  return (
    <div className="yuv-status-bar">
      <span className="status-section">
        Frame {formatFramePosition(currentFrameIndex, totalFrames)}
      </span>
      <span className="status-section">Zoom: {Math.round(zoom * 100)}%</span>
      <span className="status-section yuv-mode-indicator">
        {currentModeData?.fKey != null
          ? `${modeName} (F${currentModeData.fKey})`
          : modeName}
      </span>
      {analysisField && (
        <span
          className="status-section"
          title="This frame is two field pictures; the overlays show one field, in frame rows"
        >
          Field {analysisField.index + 1}/{analysisField.count} (
          {analysisField.parity})
        </span>
      )}
      {notice && (
        <span
          className="status-section yuv-analysis-notice"
          title={notice.detail}
          role="status"
        >
          <span className="codicon codicon-warning"></span>
          {notice.label}
        </span>
      )}
      <span className="status-section">
        {isPlaying ? (
          <span className="yuv-playing-indicator">
            <span className="codicon codicon-play"></span>
            Playing {formattedSpeed}x
          </span>
        ) : (
          <span className="yuv-paused-indicator">Paused</span>
        )}
      </span>
    </div>
  );
});
