import type { CodecModeEntry } from "./types";

/**
 * HEVC / H.265
 *
 * F1 Coding Flow | F2 Predictions | F3 Transform | F4 Reconstruction
 * F5 Loop Filter | F6 SAO         | F7 YUV
 * Info overlays: QP Map, Heat Map, MV Heat, PU Type, PU Ref Indices, PSNR
 */
export const HEVC_MODES: CodecModeEntry[] = [
  {
    fKey: 1,
    mode: "coding-flow",
    label: "Coding Flow",
    description: "CTU / CU partition tree with TU overlay",
  },
  {
    fKey: 2,
    mode: "prediction",
    label: "Predictions",
    description: "Intra direction arrows and inter MV arrows with ref indices",
  },
  {
    fKey: 3,
    mode: "transform",
    label: "Transform",
    description: "TU boundaries and non-zero coefficient indicator",
  },
  {
    fKey: 4,
    mode: "reconstruction",
    label: "Reconstruction",
    description: "Prediction + residual reconstruction stages",
  },
  {
    fKey: 5,
    mode: "loop-filter",
    label: "Loop Filter",
    description: "Deblocking boundary strength (BS 0/1/2 colour-coded)",
  },
  {
    fKey: 6,
    mode: "sao",
    label: "SAO",
    description: "SAO type per CTU: Edge (blue), Band (red), None (grey)",
  },
  {
    fKey: 7,
    mode: "yuv",
    label: "YUV",
    description: "Decoded picture without any overlay",
  },
  // ── Info overlays ──────────────────────────────────────────────────────────
  {
    fKey: null,
    mode: "qp-map",
    label: "QP Map",
    description: "Per-block QP heatmap (jet colormap)",
    isInfoOverlay: true,
  },
  {
    fKey: null,
    mode: "heat-map",
    label: "Heat Map",
    description: "Per-block bit-cost heatmap",
    isInfoOverlay: true,
  },
  {
    fKey: null,
    mode: "mv-field",
    label: "MV Heat",
    description: "Motion-vector magnitude heatmap",
    isInfoOverlay: true,
  },
  {
    fKey: null,
    mode: "pu-type",
    label: "PU Type",
    description: "PU prediction type color map (INTRA/INTER/SKIP/MERGE)",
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
    description: "Per-block PSNR heatmap (requires debug YUV reference)",
    isInfoOverlay: true,
  },
  {
    fKey: null,
    mode: "ssim-overlay",
    label: "SSIM",
    description: "Per-block SSIM map",
    isInfoOverlay: true,
  },
];
