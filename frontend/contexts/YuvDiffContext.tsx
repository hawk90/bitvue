/**
 * YuvDiff Context
 *
 * State management for the YUVDiff (debug YUV) comparison mode.
 * Debug YUV (reference-YUV comparison) workflow:
 *   1. User opens a raw YUV reference file via the Debug menu.
 *   2. Context stores the loaded state + display mode choice.
 *   3. VideoCanvas fetches frames via get_debug_yuv_frame when active.
 */

import {
  createContext,
  useContext,
  useState,
  useCallback,
  type ReactNode,
} from "react";
import {
  loadDebugYuv,
  unloadDebugYuv,
  setDebugYuvOffset as bridgeSetDebugYuvOffset,
  setDebugYuvCrop as bridgeSetDebugYuvCrop,
  getYuvDiffMetrics,
  getYuvDiffMetricsAll,
  findFirstDiffFrame,
  type YuvDiffMetricsAllResult,
} from "../services/electronBridgeService";
import { createLogger } from "../utils/logger";

const logger = createLogger("YuvDiffContext");

// ─── Types ────────────────────────────────────────────────────────────────────

export type YuvFormat = "i420" | "nv12" | "nv21" | "i422" | "i444";

export type YuvDiffDisplayMode = "decoded" | "reference" | "diff" | "amplified";

export interface YuvDiffMetrics {
  frame_index: number;
  psnr_y: number;
  psnr_u: number;
  psnr_v: number;
  psnr_avg: number;
  ssim_y: number;
  max_diff_y: number;
  has_mismatch: boolean;
}

export interface YuvDiffCrop {
  left: number;
  right: number;
  top: number;
  bottom: number;
}

const NO_CROP: YuvDiffCrop = { left: 0, right: 0, top: 0, bottom: 0 };

export interface YuvDiffLoadParams {
  path: string;
  width: number;
  height: number;
  format: YuvFormat;
  bitdepth: number;
  picture_offset?: number;
  crop?: YuvDiffCrop;
}

export interface YuvDiffState {
  /** Whether a reference YUV file is currently loaded. */
  isLoaded: boolean;
  /** Path to the loaded reference file. */
  path: string | null;
  /** Total frames available in the reference file. */
  frameCount: number;
  /** Current display mode. */
  displayMode: YuvDiffDisplayMode;
  /** Amplification factor used when displayMode === "amplified". */
  amplifyFactor: number;
  /** Frame dimensions from the loaded file. */
  width: number;
  height: number;
  /** Bit depth (8 or 10). */
  bitdepth: number;
  /** Frame offset between display index and reference index. */
  pictureOffset: number;
  /** The crop the sidecar holds. A load sets it from the load's params (none = no crop), so a
   *  reloaded reference never shows the previous file's crop (#736). */
  crop: YuvDiffCrop;
  /** Per-frame quality metrics (populated on demand). */
  metrics: YuvDiffMetrics | null;
  /** PSNR/SSIM of every frame against the reference from one decode pass (`computeStreamMetrics`);
   *  `null` until computed, and cleared whenever the reference, offset or crop changes. */
  streamMetrics: YuvDiffMetricsAllResult | null;
  /** True while a backend operation is in flight. */
  loading: boolean;
  /** Last error message from backend operations. */
  error: string | null;
}

interface YuvDiffContextType extends YuvDiffState {
  loadFile: (params: YuvDiffLoadParams) => Promise<void>;
  unloadFile: () => void;
  setDisplayMode: (mode: YuvDiffDisplayMode) => void;
  setAmplifyFactor: (factor: number) => void;
  setPictureOffset: (offset: number) => void;
  /** Sends the crop to the sidecar and takes it on only once the sidecar accepts it; a refused
   *  crop (#735) rejects with the sidecar's message and leaves the crop in effect unchanged. */
  setCrop: (crop: YuvDiffCrop) => Promise<void>;
  fetchMetrics: (frameIndex: number) => Promise<YuvDiffMetrics | null>;
  computeStreamMetrics: () => Promise<void>;
  findFirstDiff: () => Promise<number | null>;
}

// ─── Context ──────────────────────────────────────────────────────────────────

const YuvDiffContext = createContext<YuvDiffContextType | null>(null);

const INITIAL_STATE: YuvDiffState = {
  isLoaded: false,
  path: null,
  frameCount: 0,
  displayMode: "decoded",
  amplifyFactor: 8,
  width: 0,
  height: 0,
  bitdepth: 8,
  pictureOffset: 0,
  crop: NO_CROP,
  metrics: null,
  streamMetrics: null,
  loading: false,
  error: null,
};

// ─── Provider ─────────────────────────────────────────────────────────────────

export function YuvDiffProvider({ children }: { children: ReactNode }) {
  const [state, setState] = useState<YuvDiffState>(INITIAL_STATE);

  const loadFile = useCallback(async (params: YuvDiffLoadParams) => {
    setState((s) => ({ ...s, loading: true, error: null }));
    try {
      const result = await loadDebugYuv(params);

      if (!result.success) {
        setState((s) => ({
          ...s,
          loading: false,
          error: result.error ?? "Failed to load YUV file",
        }));
        return;
      }

      setState((s) => ({
        ...s,
        isLoaded: true,
        path: params.path,
        frameCount: result.frame_count,
        width: params.width,
        height: params.height,
        bitdepth: params.bitdepth,
        pictureOffset: params.picture_offset ?? 0,
        crop: params.crop ?? NO_CROP,
        metrics: null,
        streamMetrics: null,
        loading: false,
        error: null,
      }));

      logger.info(
        `Loaded debug YUV: ${params.path} (${result.frame_count} frames)`,
      );
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      logger.error("loadFile failed:", msg);
      setState((s) => ({ ...s, loading: false, error: msg }));
    }
  }, []);

  const unloadFile = useCallback(() => {
    unloadDebugYuv().catch((e) => logger.warn("unloadDebugYuv:", e));
    setState(INITIAL_STATE);
  }, []);

  const setDisplayMode = useCallback((mode: YuvDiffDisplayMode) => {
    setState((s) => ({ ...s, displayMode: mode }));
  }, []);

  const setAmplifyFactor = useCallback((factor: number) => {
    setState((s) => ({ ...s, amplifyFactor: factor }));
  }, []);

  const setPictureOffset = useCallback((offset: number) => {
    setState((s) => ({ ...s, pictureOffset: offset, streamMetrics: null }));
    bridgeSetDebugYuvOffset(offset).catch((e) =>
      logger.warn("setDebugYuvOffset:", e),
    );
  }, []);

  const setCrop = useCallback(async (crop: YuvDiffCrop) => {
    await bridgeSetDebugYuvCrop(crop);
    setState((s) => ({ ...s, crop, streamMetrics: null }));
  }, []);

  const fetchMetrics = useCallback(
    async (frameIndex: number): Promise<YuvDiffMetrics | null> => {
      if (!state.isLoaded) return null;
      try {
        const metrics = await getYuvDiffMetrics(frameIndex);
        setState((s) => ({ ...s, metrics }));
        return metrics;
      } catch (err) {
        logger.warn("fetchMetrics:", err);
        return null;
      }
    },
    [state.isLoaded],
  );

  const computeStreamMetrics = useCallback(async () => {
    if (!state.isLoaded) return;
    setState((s) => ({ ...s, loading: true, error: null }));
    try {
      const streamMetrics = await getYuvDiffMetricsAll();
      setState((s) => ({ ...s, streamMetrics, loading: false }));
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      logger.warn("computeStreamMetrics:", msg);
      setState((s) => ({ ...s, loading: false, error: msg }));
    }
  }, [state.isLoaded]);

  const findFirstDiff = useCallback(async (): Promise<number | null> => {
    if (!state.isLoaded) return null;
    setState((s) => ({ ...s, loading: true, error: null }));
    try {
      const result = await findFirstDiffFrame();
      setState((s) => ({ ...s, loading: false }));
      return result.frame_index ?? null;
    } catch (err) {
      // Shown, not only logged: a failed scan must not look like "no difference found" (#735).
      const msg = err instanceof Error ? err.message : String(err);
      logger.warn("findFirstDiff:", msg);
      setState((s) => ({ ...s, loading: false, error: msg }));
      return null;
    }
  }, [state.isLoaded]);

  return (
    <YuvDiffContext.Provider
      value={{
        ...state,
        loadFile,
        unloadFile,
        setDisplayMode,
        setAmplifyFactor,
        setPictureOffset,
        setCrop,
        fetchMetrics,
        computeStreamMetrics,
        findFirstDiff,
      }}
    >
      {children}
    </YuvDiffContext.Provider>
  );
}

// ─── Hook ─────────────────────────────────────────────────────────────────────

export function useYuvDiff(): YuvDiffContextType {
  const ctx = useContext(YuvDiffContext);
  if (!ctx) throw new Error("useYuvDiff must be used inside YuvDiffProvider");
  return ctx;
}
