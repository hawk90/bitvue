import type { CodecModeEntry } from "./types";

/**
 * MPEG-2 Video
 *
 * F1 Predictions | F2 Transform | F3 YUV
 * Info overlays: QP Map, Simple Motion
 */
export const MPEG2_MODES: CodecModeEntry[] = [
  {
    fKey: 1,
    mode: "prediction",
    label: "Predictions",
    description: "Macroblock I/P/B prediction modes with MV arrows",
  },
  {
    fKey: 2,
    mode: "transform",
    label: "Transform",
    description: "8×8 DCT block boundaries",
  },
  {
    fKey: 3,
    mode: "yuv",
    label: "YUV",
    description: "Decoded picture without any overlay",
  },
  // ── Info overlays ──────────────────────────────────────────────────────────
  {
    fKey: null,
    mode: "qp-map",
    label: "QP Map",
    description: "Per-MB quantizer scale heatmap",
    isInfoOverlay: true,
  },
  {
    fKey: null,
    mode: "simple-motion",
    label: "Simple MV",
    description: "Simplified motion vector arrows",
    isInfoOverlay: true,
  },
];
