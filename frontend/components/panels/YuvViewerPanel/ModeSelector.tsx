/**
 * Mode Selector Component
 *
 * Dropdown for selecting the visualization mode.
 * Modes are codec-aware: the list changes based on which codec is loaded.
 */

import { memo } from "react";
import type { VisualizationMode } from "../../../contexts/ModeContext";
import {
  type CodecModeEntry,
  resolveModeEntry,
} from "../../../utils/codecModeRegistry";

interface ModeSelectorProps {
  currentMode: VisualizationMode;
  onModeChange: (mode: VisualizationMode) => void;
  /** Injected from YuvViewerPanel — avoids a redundant context read. */
  availableModes: CodecModeEntry[];
}

export const ModeSelector = memo(function ModeSelector({
  currentMode,
  onModeChange,
  availableModes,
}: ModeSelectorProps) {
  // A legacy mode entered from the Mode menu (Residuals, AV1 Features, #979) is not in the codec's
  // list: it gets an option of its own so the dropdown names it. Showing the list's first entry
  // instead claimed F1 was on while another view was. Any other mode outside the list still falls
  // back to the first entry.
  const current = resolveModeEntry(currentMode, availableModes);
  const extra =
    current && !availableModes.some((m) => m.mode === current.mode)
      ? current
      : null;
  const safeValue = current
    ? current.mode
    : (availableModes[0]?.mode ?? "overview");

  return (
    <div className="yuv-toolbar-group">
      <span className="yuv-mode-label">Mode:</span>
      <select
        value={safeValue}
        onChange={(e) => onModeChange(e.target.value as VisualizationMode)}
        className="yuv-mode-select"
        title="Visualization Mode"
        aria-label="Visualization mode"
      >
        {availableModes.map((entry) => (
          <option key={entry.mode} value={entry.mode}>
            {entry.fKey != null ? `F${entry.fKey}` : "  "} — {entry.label}
          </option>
        ))}
        {extra && (
          <option key={extra.mode} value={extra.mode}>
            {extra.label}
          </option>
        )}
      </select>
    </div>
  );
});

/**
 * Codec badge shown next to the mode selector when a file is loaded.
 */
export const CodecBadge = memo(function CodecBadge({
  codec,
}: {
  codec: string | null;
}) {
  if (!codec) return null;
  return (
    <div className="yuv-toolbar-group">
      <span className="yuv-codec-badge" title={`Active codec: ${codec}`}>
        {codec}
      </span>
    </div>
  );
});
