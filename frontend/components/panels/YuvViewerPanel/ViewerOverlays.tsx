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
}

export function ViewerOverlays({
  currentFrameIndex,
  isLoading,
  loadError,
  hasFrame,
  onRetry,
  noDecoderCodec,
}: ViewerOverlaysProps) {
  if (noDecoderCodec) {
    const name = codecDisplayName(noDecoderCodec);
    return (
      <div className="yuv-no-decoder-notice" role="status">
        <span className="codicon codicon-info"></span>
        <span>
          <strong>No {name} decoder in this build</strong> -- the decoded
          picture is not shown. Overlays, syntax and frame data are read from
          the bitstream.
        </span>
      </div>
    );
  }
  return (
    <>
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
