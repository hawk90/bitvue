/**
 * Info Panel Component
 *
 * Displays basic file and frame information in the bottom panel area
 */

import { memo } from "react";
import type { FrameInfo } from "../../types/video";
import { formatFrameNumber } from "../../utils/frameNumber";
import "./InfoPanel.css";

interface InfoPanelProps {
  /** Current file path */
  filePath?: string;
  /** Total number of frames */
  frameCount: number;
  /** Current frame index */
  currentFrameIndex: number;
  /** Current frame data */
  currentFrame: FrameInfo | null;
}

export const InfoPanel = memo(function InfoPanel({
  filePath,
  frameCount,
  currentFrameIndex,
  currentFrame,
}: InfoPanelProps) {
  return (
    <div className="bottom-panel-content info-panel">
      <div className="info-grid">
        <span className="info-label">File:</span>
        {/* One line, cut at the start so the file name stays visible; full path on hover (#716) */}
        <span className="info-value info-path" title={filePath || undefined}>
          <span dir="ltr">{filePath || "N/A"}</span>
        </span>

        <span className="info-label">Frames:</span>
        <span className="info-value">{frameCount}</span>

        <span className="info-label">Current Frame:</span>
        <span className="info-value">
          {formatFrameNumber(currentFrameIndex)}
        </span>

        <span className="info-label">Frame Type:</span>
        <span className="info-value">
          {currentFrame?.frame_type && currentFrame.frame_type !== "UNKNOWN"
            ? currentFrame.frame_type
            : "N/A"}
        </span>

        <span className="info-label">Size:</span>
        <span className="info-value">
          {currentFrame?.size
            ? `${(currentFrame.size / 1024).toFixed(2)} KB`
            : "N/A"}
        </span>
      </div>
    </div>
  );
});

export default InfoPanel;
