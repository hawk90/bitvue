import type { CodecModeEntry } from "./types";

/**
 * VP9
 *
 * F1 Coding Flow | F2 Predictions | F3 Transform | F4 Reconstruction
 * F5 Loop Filter | F6 YUV
 * Info overlays: Heat Map, Block Type, Efficiency Map, PSNR
 */
export const VP9_MODES: CodecModeEntry[] = [
  {
    fKey: 1,
    mode: "coding-flow",
    label: "Coding Flow",
    description: "Superblock 64×64 → sub-block partition tree",
  },
  {
    fKey: 2,
    mode: "prediction",
    label: "Predictions",
    description: "Intra / inter prediction modes with MV arrows",
  },
  {
    fKey: 3,
    mode: "transform",
    label: "Transform",
    description: "Transform block sizes (4×4 to 32×32)",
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
    description: "Deblocking filter level per block",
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
    mode: "heat-map",
    label: "Heat Map",
    description: "Per-block bit-cost heatmap",
    isInfoOverlay: true,
  },
  {
    fKey: null,
    mode: "qp-map",
    label: "QP Map",
    description: "Segment QP heatmap",
    isInfoOverlay: true,
  },
  {
    fKey: null,
    mode: "block-type",
    label: "Block Type",
    description: "Block prediction type color map",
    isInfoOverlay: true,
  },
  {
    fKey: null,
    mode: "efficiency-map",
    label: "Efficiency",
    description: "Bits-per-pixel efficiency heatmap",
    isInfoOverlay: true,
  },
  {
    fKey: null,
    mode: "psnr-overlay",
    label: "PSNR",
    description: "Per-block PSNR heatmap (requires debug YUV reference)",
    isInfoOverlay: true,
  },
];
