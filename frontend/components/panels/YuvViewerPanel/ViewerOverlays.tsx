/**
 * Loading / load-error / no-frame overlays over the player area.
 */

interface ViewerOverlaysProps {
  currentFrameIndex: number;
  isLoading: boolean;
  loadError: string | null;
  /** Something is on screen (a decoded frame or an image). */
  hasFrame: boolean;
  onRetry: () => void;
}

export function ViewerOverlays({
  currentFrameIndex,
  isLoading,
  loadError,
  hasFrame,
  onRetry,
}: ViewerOverlaysProps) {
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
