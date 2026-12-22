/**
 * Loads the frame on screen: the decoded picture (or the debug YUV reference's frame when one is
 * loaded) and its analysis grids, which are also merged into the frames context.
 */

import { useEffect, useState } from "react";
import {
  getDecodedFrameYuvCancellable,
  getDebugYuvFrame,
  getFrameAnalysis,
  bridgeYuvToFrame,
} from "../../../services/electronBridgeService";
import { useFrameData } from "../../../contexts/FrameDataContext";
import { useYuvDiff } from "../../../contexts/YuvDiffContext";
import { createLogger } from "../../../utils/logger";
import type { YUVFrame } from "../../../utils/yuvRenderer";
import type { FrameAnalysisData } from "../../../types/video";

const logger = createLogger("YuvViewerPanel");

/**
 * `noDecoder`: the stream's codec has no decoder in this build (the sidecar's
 * `decode_available: false`). No picture is requested then -- the viewer shows a "no decoder"
 * state, not an error -- and only the analysis is loaded.
 */
export function useViewerFrameLoad(
  currentFrameIndex: number,
  noDecoder = false,
) {
  const { setFrames } = useFrameData();

  // Image and loading state
  const [frameImage, setFrameImage] = useState<HTMLImageElement | null>(null);
  const [isLoading, setIsLoading] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  // Retry counter — incrementing triggers a reload via useEffect
  const [retryCount, setRetryCount] = useState(0);

  // Decoded-pixel state, via the Electron bridge (no base64) -- getDecodedFrameYuv for the real
  // stream, or getDebugYuvFrame when a debug YUV reference is loaded (see the debugYuvLoaded
  // branch below); both converge on the same bridgeYuvToFrame conversion.
  const [decodedFrame, setDecodedFrame] = useState<YUVFrame | null>(null);

  // Analysis data state
  const [frameAnalysis, setFrameAnalysis] = useState<FrameAnalysisData | null>(
    null,
  );

  // Debug YUV diff state
  const {
    isLoaded: debugYuvLoaded,
    displayMode: debugDisplayMode,
    amplifyFactor: debugAmplifyFactor,
  } = useYuvDiff();

  // Load frame and analysis data when currentFrameIndex changes
  useEffect(() => {
    let cancelled = false;
    // Set only while a real (non-debug-YUV) decode is in flight -- calling this on cleanup tells
    // bitvue-sidecar to stop decoding a frame the user already scrubbed past, instead of just
    // discarding the result client-side once it eventually arrives (see decode_session.rs's
    // cancel_flag wiring and SidecarClient.getDecodedFrameYuvCancellable's doc).
    let cancelDecode: (() => void) | null = null;

    const loadFrame = async (frameIndex: number) => {
      setIsLoading(true);
      setLoadError(null);
      try {
        // When debug YUV is loaded, fetch via the bridge's getDebugYuvFrame instead -- same
        // raw-bytes wire shape as getDecodedFrameYuv, so both paths converge on bridgeYuvToFrame.
        if (debugYuvLoaded) {
          const debugFrame = await getDebugYuvFrame(
            frameIndex,
            debugDisplayMode,
            debugDisplayMode === "amplified" ? debugAmplifyFactor : undefined,
          );
          if (cancelled) return;
          setDecodedFrame(bridgeYuvToFrame(debugFrame));
          setFrameImage(null);
          setIsLoading(false);
          return;
        }

        // No decoder for this codec in this build: nothing to request, and no picture is
        // guessed or kept from another frame.
        if (noDecoder) {
          setDecodedFrame(null);
          setFrameImage(null);
          return;
        }

        // Real decode path, via the Electron bridge -- AV1/IVF only, matches this app's stream
        // "A" convention (see FileStateContext/electronBridgeService callers).
        const { promise, cancel } = getDecodedFrameYuvCancellable(
          "A",
          frameIndex,
        );
        cancelDecode = cancel;
        const decoded = await promise;

        if (cancelled) return;

        setDecodedFrame(bridgeYuvToFrame(decoded));
        setFrameImage(null);
        logger.debug(
          "Loaded YUV frame:",
          frameIndex,
          "size:",
          decoded.width,
          "x",
          decoded.height,
        );
      } catch (error) {
        if (cancelled) return;
        logger.error("Failed to load frame:", error);
        setLoadError("Failed to load frame — check console for details");
      } finally {
        if (!cancelled) setIsLoading(false);
      }
    };

    const loadFrameAnalysis = async (frameIndex: number) => {
      try {
        const result = await getFrameAnalysis(frameIndex);

        if (cancelled) return;

        // Update frame with analysis data
        setFrameAnalysis(result);

        // Merge analysis data into frames context
        setFrames((prevFrames) => {
          const newFrames = [...prevFrames];
          if (newFrames[frameIndex]) {
            newFrames[frameIndex] = {
              ...newFrames[frameIndex],
              qp_grid: result.qp_grid,
              energy_grid: result.energy_grid,
              bit_grid: result.bit_grid,
              mv_grid: result.mv_grid,
              partition_grid: result.partition_grid,
              prediction_mode_grid: result.prediction_mode_grid,
              transform_grid: result.transform_grid,
              mb_type_grid: result.mb_type_grid,
              ref_idx_grid: result.ref_idx_grid,
              width: result.width,
              height: result.height,
            };
          }
          return newFrames;
        });
      } catch (error) {
        if (cancelled) return;
        logger.error("Failed to load frame analysis:", error);
      }
    };

    // Run both loads in parallel
    Promise.all([
      loadFrame(currentFrameIndex),
      loadFrameAnalysis(currentFrameIndex),
    ]).catch((err) => {
      logger.error("Frame load error:", err);
    });

    return () => {
      cancelled = true;
      cancelDecode?.();
    };
  }, [
    currentFrameIndex,
    retryCount,
    setFrames,
    debugYuvLoaded,
    debugDisplayMode,
    debugAmplifyFactor,
    noDecoder,
  ]);

  const retry = () => setRetryCount((c) => c + 1);

  return {
    frameImage,
    decodedFrame,
    frameAnalysis,
    isLoading,
    loadError,
    retry,
  };
}
