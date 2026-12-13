/**
 * The player's full-area analysis views (Deblocking / Residuals / AV1 Features), shown instead of
 * VideoCanvas in their modes.
 */

import type { RefObject } from "react";
import { DeblockingView } from "../../Player/views/DeblockingView";
import { ResidualsView } from "../../Player/views/ResidualsView";
import { AV1FeaturesView } from "../../Player/views/AV1FeaturesView";
import type { VisualizationMode } from "../../../contexts/ModeContext";
import type { FrameInfo } from "../../../types/video";
import type { Colorspace, YUVFrame } from "../../../utils/yuvRenderer";

/** True for the modes drawn by an analysis view instead of VideoCanvas. */
export function isAnalysisViewMode(mode: VisualizationMode): boolean {
  return (
    mode === "deblocking" ||
    mode === "loop-filter" ||
    mode === "residuals" ||
    mode === "av1-features"
  );
}

interface AnalysisViewProps {
  mode: VisualizationMode;
  frame: FrameInfo | null;
  decodedFrame: YUVFrame | null;
  frameImage: HTMLImageElement | null;
  codec: string | null;
  colorspace: Colorspace;
  zoom: number;
  containerRef: RefObject<HTMLDivElement | null>;
}

export function AnalysisView({
  mode,
  frame,
  decodedFrame,
  frameImage,
  codec,
  colorspace,
  zoom,
  containerRef,
}: AnalysisViewProps) {
  const width = decodedFrame?.width ?? frameImage?.width ?? 1920;
  const height = decodedFrame?.height ?? frameImage?.height ?? 1080;

  return mode === "deblocking" || mode === "loop-filter" ? (
    <div className="yuv-analysis-view-container">
      <DeblockingView
        frame={frame}
        width={width}
        height={height}
        codec={codec ?? undefined}
        yuvData={decodedFrame ?? undefined}
        colorspace={colorspace}
        zoom={zoom}
        containerRef={containerRef}
      />
    </div>
  ) : mode === "residuals" ? (
    <div className="yuv-analysis-view-container">
      <ResidualsView
        frame={frame}
        width={width}
        height={height}
        zoom={zoom}
        containerRef={containerRef}
      />
    </div>
  ) : (
    <div className="yuv-analysis-view-container">
      {/* "av1-features" is the legacy catch-all (reachable via the info-overlay menu, not an
          F-key -- see codecModeRegistry.ts) that shows all four sections side by side. The
          individual per-feature F-keys (cdef-filter/loop-restoration/film-grain/super-res)
          used to route here too, showing only their one section -- but each of those already
          has a real, data-driven video overlay in OverlayRenderer (Av1CdefRenderer/
          Av1LoopRestorationRenderer/Av1FilmGrainRenderer/Av1SuperResRenderer, matching
          codecModeRegistry.ts's per-key descriptions exactly), which this branch was
          permanently shadowing -- same bug as "coding-flow" (see that fix's commit). Now only
          the true catch-all stays here; the individual F-keys fall through to VideoCanvas,
          which already receives `av1Features` and reaches OverlayRenderer's real per-mode
          cases. */}
      <AV1FeaturesView
        frame={frame}
        width={width}
        height={height}
        zoom={zoom}
        containerRef={containerRef}
      />
    </div>
  );
}
