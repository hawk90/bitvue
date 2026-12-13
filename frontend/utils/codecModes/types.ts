/**
 * Types shared by the codec mode registry (`../codecModeRegistry.ts`) and its per-codec tables.
 */

// ─── All possible visualization modes across all codecs ──────────────────────

export type VisualizationMode =
  // ── Common ────────────────────────────────────────────────────────────────
  | "yuv" // Pure decoded frame, no overlay (replaces "overview")
  | "coding-flow" // Block partition tree (CTU/CU/SB structure)
  | "prediction" // Intra/inter prediction mode visualization
  | "transform" // Transform block sizes and types
  | "reconstruction" // Prediction + residual reconstruction stages
  | "loop-filter" // Deblocking filter boundary strength
  | "qp-map" // QP heatmap (info overlay)
  | "heat-map" // Bit-cost heatmap (info overlay)
  | "mv-field" // Motion vector field
  | "reference" // Reference frame dependency graph
  | "residuals" // Residual energy heatmap
  // ── HEVC / VVC shared ─────────────────────────────────────────────────────
  | "sao" // Sample Adaptive Offset filter
  // ── VVC exclusive ─────────────────────────────────────────────────────────
  | "dual-tree" // VVC dual-tree partitioning (luma / chroma separate)
  | "inverse-map" // LMCS inverse mapping visualization
  | "adaptive-filter" // ALF (Adaptive Loop Filter) parameters
  // ── AV1 exclusive ─────────────────────────────────────────────────────────
  | "cdef-filter" // CDEF direction / strength per superblock
  | "super-res" // Downscale + upscale regions
  | "loop-restoration" // Wiener / self-guided restoration units
  | "film-grain" // Film grain synthesis — before vs after
  // ── AVS3 exclusive ────────────────────────────────────────────────────────
  | "esao" // Enhanced SAO (AVS3)
  | "ccsao" // Cross-Component SAO (AVS3)
  // ── JPEG XS exclusive ─────────────────────────────────────────────────────
  | "precinct" // Precinct boundary visualization
  | "dequant" // De-quantized coefficients
  | "mct" // Multiple Component Transform
  | "nlt" // Non-Linear Transform
  // ── VC-3 / DNxHD exclusive ────────────────────────────────────────────────
  | "segment" // DNxHD segment / macroblock grid
  // ── Dedicated info-overlay modes ─────────────────────────────────────────
  | "psnr-overlay" // Per-block PSNR heatmap (requires debug YUV reference)
  | "ssim-overlay" // Per-block SSIM map (HEVC only)
  | "block-type" // Block type color map (AV1, VP9)
  | "pu-type" // PU prediction type color map (HEVC)
  | "mb-type" // MB prediction type color map (AVC)
  | "reference-indices" // Reference list index color map (HEVC, AVC)
  | "efficiency-map" // Bits-per-pixel efficiency heatmap (AV1, VP9)
  | "inter-memory" // Inter prediction memory access heatmap (VVC)
  | "simple-motion" // Simplified MV arrows (all codecs)
  // ── Legacy / fallback ─────────────────────────────────────────────────────
  | "deblocking" // Alias kept for backward compat (= loop-filter)
  | "av1-features" // Legacy AV1 catch-all (superseded by individual modes)
  | "overview"; // No-codec default (welcome / no file loaded)

// ─── Registry entry ──────────────────────────────────────────────────────────

export interface CodecModeEntry {
  /** F-key number (1–12). null = info overlay (toggle, no F-key). */
  fKey: number | null;
  mode: VisualizationMode;
  label: string;
  description: string;
  /** If true, rendered as an overlay ON TOP of the current main mode. */
  isInfoOverlay?: boolean;
}
