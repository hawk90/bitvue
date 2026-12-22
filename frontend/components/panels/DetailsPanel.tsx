/**
 * Details Panel Component
 *
 * Displays detailed frame information in the bottom panel area
 */

import { memo } from "react";
import { frameKind } from "../../utils/frameType";
import "./DetailsPanel.css";

export interface FrameDetails {
  frame_type?: string;
  /** H.265 / H.266: the picture's NAL unit type (TRAIL_R, RASL_N, CRA_NUT, ...); VP9: the frame
   *  kind, ", hidden" for a frame that is not shown, or SHOW_EXISTING_FRAME and its slot. */
  picture_type?: string;
  temporal_id?: number;
  display_order?: number;
  coding_order?: number;
  ref_frames?: number[];
}

interface DetailsPanelProps {
  /** Current frame detailed information */
  frame: FrameDetails | null;
}

/**
 * Custom comparison for DetailsPanel props
 * Performs deep comparison for frame object to prevent unnecessary re-renders
 */
function arePropsEqual(
  prevProps: DetailsPanelProps,
  nextProps: DetailsPanelProps,
): boolean {
  // Quick null checks
  if (prevProps.frame === nextProps.frame) return true;
  if (!prevProps.frame || !nextProps.frame) return false;

  // Compare individual properties
  return (
    prevProps.frame.frame_type === nextProps.frame.frame_type &&
    prevProps.frame.picture_type === nextProps.frame.picture_type &&
    prevProps.frame.temporal_id === nextProps.frame.temporal_id &&
    prevProps.frame.display_order === nextProps.frame.display_order &&
    prevProps.frame.coding_order === nextProps.frame.coding_order &&
    // Deep compare ref_frames arrays
    prevProps.frame.ref_frames?.length === nextProps.frame.ref_frames?.length &&
    (prevProps.frame.ref_frames === nextProps.frame.ref_frames ||
      JSON.stringify(prevProps.frame.ref_frames) ===
        JSON.stringify(nextProps.frame.ref_frames))
  );
}

/** Shown for a value the stream's analysis does not provide (never a guessed value). */
export const NOT_AVAILABLE = "—";

/** A frame's references: the list when the analysis gives one; "None" when it gives an empty
 *  list or the frame is intra coded (I / IDR / KEY / intra-only frames reference nothing);
 *  "not available" when an inter frame's references are unknown (H.264: reference lists are not
 *  built) -- never "None" for those. */
export function referencesText(
  refFrames: number[] | undefined,
  frameType?: string,
): string {
  if (refFrames !== undefined && refFrames.length > 0) {
    return refFrames.join(", ");
  }
  if (refFrames !== undefined || frameKind(frameType) === "i") return "None";
  return "not available";
}

export const DetailsPanel = memo(function DetailsPanel({
  frame,
}: DetailsPanelProps) {
  return (
    <div className="bottom-panel-content details-panel">
      <div className="details-grid">
        {frame?.picture_type !== undefined && (
          <>
            <span className="details-label">Picture Type:</span>
            {/* VP9's "INTER_FRAME, hidden" / "SHOW_EXISTING_FRAME, slot 6" is longer than the
                column: it wraps (after the comma first) instead of being cut off */}
            <span
              className="details-value details-wrap"
              title={frame.picture_type}
            >
              {frame.picture_type}
            </span>
          </>
        )}
        <span className="details-label">Temporal Layer:</span>
        <span className="details-value">
          {frame?.temporal_id ?? NOT_AVAILABLE}
        </span>

        <span className="details-label">Display Order:</span>
        <span className="details-value">{frame?.display_order ?? "N/A"}</span>

        <span className="details-label">Coding Order:</span>
        <span className="details-value">{frame?.coding_order ?? "N/A"}</span>

        <span className="details-label">References:</span>
        {/* A list of up to 7 numbers: below its label when the panel is narrow (#716) */}
        <span className="details-value details-refs">
          {frame
            ? referencesText(frame.ref_frames, frame.frame_type)
            : NOT_AVAILABLE}
        </span>
      </div>
    </div>
  );
}, arePropsEqual);

export default DetailsPanel;
