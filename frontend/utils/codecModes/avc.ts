import type { CodecModeEntry } from "./types";

/**
 * AVC / H.264
 *
 * F1 Coding Flow | F2 Predictions | F3 Transform | F4 Reconstruction
 * F5 Loop Filter | F6 YUV
 * Info overlays: QP Map, Heat Map, MB Type, MB Ref Indices, PSNR
 */
export const AVC_MODES: CodecModeEntry[] = [
  {
    fKey: 1,
    mode: "coding-flow",
    label: "Coding Flow",
    description: "Macroblock and sub-MB partition boundaries",
  },
  {
    fKey: 2,
    mode: "prediction",
    label: "Predictions",
    description: "Intra / inter prediction with MV arrows per partition",
  },
  {
    fKey: 3,
    mode: "transform",
    label: "Transform",
    description: "4×4 / 8×8 transform block boundaries",
  },
  {
    fKey: 4,
    mode: "reconstruction",
    label: "Reconstruction",
    description: "Reconstruction stages",
  },
  {
    fKey: 5,
    mode: "loop-filter",
    label: "Loop Filter",
    description: "Deblocking boundary strength (BS 0–4)",
  },
  {
    fKey: 6,
    mode: "yuv",
    label: "YUV",
    description: "Decoded picture without any overlay",
  },
  // ── Info overlays ──────────────────────────────────────────────────────────
  {
    fKey: null,
    mode: "qp-map",
    label: "QP Map",
    description: "Per-MB QP heatmap",
    isInfoOverlay: true,
  },
  {
    fKey: null,
    mode: "heat-map",
    label: "Heat Map",
    description: "Per-MB bit-cost heatmap",
    isInfoOverlay: true,
  },
  {
    fKey: null,
    mode: "mb-type",
    label: "MB Type",
    description: "Macroblock prediction type color map (I/P/B/Skip)",
    isInfoOverlay: true,
  },
  {
    fKey: null,
    mode: "reference-indices",
    label: "Ref Indices",
    description: "Reference list index color map (L0/L1/BI per partition)",
    isInfoOverlay: true,
  },
  {
    fKey: null,
    mode: "psnr-overlay",
    label: "PSNR",
    description: "Per-MB PSNR heatmap (requires debug YUV reference)",
    isInfoOverlay: true,
  },
];
