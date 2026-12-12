/**
 * Color Utilities for Overlay Rendering
 *
 * Color palettes and interpolation functions for visualization modes
 */

import type { ColorStop } from "../types";
import { getCssVar } from "../../../../utils/css";

/**
 * 4-stop RGB ramp for QP heatmap
 * Blue → Cyan → Yellow → Red
 */
export const QP_COLOR_STOPS: ColorStop[] = [
  { t: 0.0, r: 0, g: 70, b: 255 }, // Blue
  { t: 0.35, r: 0, g: 200, b: 180 }, // Cyan
  { t: 0.65, r: 255, g: 190, b: 0 }, // Yellow
  { t: 1.0, r: 255, g: 40, b: 40 }, // Red
];

/**
 * Prediction mode color palette, keyed by the sidecar's wire code (`prediction_mode_to_wire`,
 * frame_analysis.rs). Names for the same codes: `AV1_PREDICTION_MODE_NAMES`.
 *
 * INTRA modes (0-13, AV1 spec `y_mode`/`uv_mode` numbers): Blue/Purple tones
 * INTER modes (64+): Green/Yellow tones
 */
export const PREDICTION_MODE_COLORS: Record<number, string> = {
  // INTRA modes
  0: "#4a90d9", // DC_PRED
  1: "#5a9fe8", // V_PRED
  2: "#6aaff7", // H_PRED
  3: "#7abfd0", // D45_PRED
  4: "#8acff9", // D135_PRED
  5: "#9adf08", // D113_PRED
  6: "#aaef17", // D157_PRED
  7: "#baff26", // D203_PRED
  8: "#caff35", // D67_PRED
  9: "#daff44", // SMOOTH_PRED
  10: "#eaff53", // SMOOTH_V_PRED
  11: "#faff62", // SMOOTH_H_PRED
  12: "#0a9f71", // PAETH_PRED
  13: "#1aaf80", // UV_CFL_PRED (chroma only; the sidecar sends luma modes)

  // INTER modes
  64: "#2da44e", // NewMv - New motion vector
  65: "#3db45d", // NearestMv - Nearest reference
  66: "#4dc46c", // NearMv - Near reference
  67: "#5dd47b", // unused (AV1 has no ZeroMV)
  68: "#6de48a", // GlobalMv - Global motion
  69: "#7df499", // Compound modes
};

/**
 * Display name per wire code. Intra codes are the AV1 spec's `intra_frame_y_mode`/`uv_mode`
 * numbers (6.10.22) with `_PRED` dropped; inter codes come from the sidecar's
 * `prediction_mode_to_wire` (frame_analysis.rs). AV1 has no "ZeroMV" mode, so 67 is unused; all 8
 * compound modes share 69. The sidecar test
 * `prediction_mode_names_match_the_rust_enum` checks this table against `PredictionMode`.
 */
export const AV1_PREDICTION_MODE_NAMES: Record<number, string> = {
  0: "DC",
  1: "V",
  2: "H",
  3: "D45",
  4: "D135",
  5: "D113",
  6: "D157",
  7: "D203",
  8: "D67",
  9: "SMOOTH",
  10: "SMOOTH_V",
  11: "SMOOTH_H",
  12: "PAETH",
  13: "UV_CFL",
  64: "NEWMV",
  65: "NEARESTMV",
  66: "NEARMV",
  68: "GLOBALMV",
  69: "Compound",
};

/**
 * Transform size color palette
 * Based on AV1 transform sizes (4x4 to 64x64)
 */
export const TX_SIZE_COLORS: Record<number, string> = {
  0: "#ffb86c", // Tx4x4 - Orange
  1: "#75beff", // Tx8x8 - Blue
  2: "#89d185", // Tx16x16 - Green
  3: "#007acc", // Tx32x32 - Dark blue
  4: "#e03131", // Tx64x64 - Red
};

/**
 * Get frame type color from CSS variables
 * Note: Canvas rendering needs hex fallbacks since CSS variables don't resolve in canvas
 */
export function getFrameTypeColor(frameType: string): string {
  switch (frameType) {
    case "I":
    case "KEY":
      return getCssVar("--frame-i") || "#e03131";
    case "P":
      return getCssVar("--frame-p") || "#2da44e";
    case "B":
      return getCssVar("--frame-b") || "#1f7ad9";
    default:
      return getCssVar("--text-secondary") || "#cccccc";
  }
}

/**
 * Get prediction mode name for display. A code outside `AV1_PREDICTION_MODE_NAMES` gets
 * `Mode<n>`, never a neighbouring mode's name.
 */
export function getPredictionModeName(mode: number): string {
  return Object.prototype.hasOwnProperty.call(AV1_PREDICTION_MODE_NAMES, mode)
    ? AV1_PREDICTION_MODE_NAMES[mode]
    : `Mode${mode}`;
}

/**
 * Get transform size name for display
 */
export function getTxSizeName(txSize: number): string {
  const names = ["4x4", "8x8", "16x16", "32x32", "64x64"];
  return names[txSize] || `Tx${txSize}`;
}

/**
 * Get transform size in pixels from tx value
 */
export function getTxSizePixels(txSize: number): number {
  const sizes = [4, 8, 16, 32, 64];
  return sizes[txSize] || 16;
}
