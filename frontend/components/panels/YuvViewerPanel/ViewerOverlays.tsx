/**
 * Loading / load-error / no-frame overlays over the player area.
 */

import { codecDisplayName } from "../../../utils/codecName";

interface ViewerOverlaysProps {
  currentFrameIndex: number;
  isLoading: boolean;
  loadError: string | null;
  /** Something is on screen (a decoded frame or an image). */
  hasFrame: boolean;
  onRetry: () => void;
  /** The stream's codec when this build has no decoder for it: the picture area says so (not
   *  an error) and the overlays are drawn over an empty frame-sized canvas. */
  noDecoderCodec?: string | null;
  /** The frame on screen has no analysis data (provenance `scaffold`): no overlay is drawn on
   *  it and this line says so, instead of a "not available" text drawn inside the frame (which
   *  a small frame cuts off). */
  noAnalysisData?: boolean;
}

export function ViewerOverlays({
  currentFrameIndex,
  isLoading,
  loadError,
  hasFrame,
  onRetry,
  noDecoderCodec,
  noAnalysisData = false,
}: ViewerOverlaysProps) {
  // Plain lines in the viewer's flow, between the picture area and the status bar: they cover
  // neither the toolbar nor the overlays.
  const notices = (
    <>
      {noDecoderCodec && (
        <div className="yuv-no-decoder-notice" role="status">
          <span className="codicon codicon-info"></span>
          <span>
            <strong>
              No {codecDisplayName(noDecoderCodec)} decoder in this build
            </strong>{" "}
            -- the decoded picture is not shown. Overlays, syntax and frame data
            are read from the bitstream.
          </span>
        </div>
      )}
      {noAnalysisData && (
        <div className="yuv-no-decoder-notice yuv-no-analysis-notice">
          <span className="codicon codicon-info"></span>
          <span>
            <strong>No analysis data for frame {currentFrameIndex}</strong> --
            nothing of it was decoded, so no overlay is drawn.
          </span>
        </div>
      )}
    </>
  );
  if (noDecoderCodec) return notices;
  return (
    <>
      {notices}
      {isLoading && (
        <div className="yuv-loading-overlay">
          <span className="codicon codicon-loading codicon-spin"></span>
          <span>Loading frame {currentFrameIndex}...</span>
        </div>
      )}

      {loadError && !isLoading && (
        <div className="yuv-error-overlay">
          <span className="codicon codicon-error"></span>
          <span className="yuv-error-message">{loadError}</span>
          <button className="yuv-error-retry" onClick={onRetry}>
            <span className="codicon codicon-refresh"></span>
            Retry
          </button>
        </div>
      )}

      {!hasFrame && !isLoading && !loadError && (
        <div className="yuv-placeholder-overlay">
          <span className="codicon codicon-device-camera"></span>
          <span>No frame loaded</span>
          <span style={{ fontSize: "11px", opacity: 0.7 }}>
            Use arrow keys or toolbar to navigate
          </span>
        </div>
      )}
    </>
  );
}
