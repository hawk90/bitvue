import type { CodecModeEntry } from "./types";

/**
 * AV1
 *
 * F1 Coding Flow | F2 Predictions | F3 Transform | F4 Reconstruction
 * F5 Loop Filter | F6 CDEF Filter | F7 SuperRes Filter
 * F8 Loop Restoration | F9 Film Grain Pixels | F10 YUV
 * Info overlays: QP Map, Heat Map, Efficiency Map, Block Type, PSNR
 */
export const AV1_MODES: CodecModeEntry[] = [
  {
    fKey: 1,
    mode: "coding-flow",
    label: "Coding Flow",
    description: "Superblock → block partition (quad / rectangular splits)",
  },
  {
    fKey: 2,
    mode: "prediction",
    label: "Predictions",
    description:
      "63 intra direction modes, inter MV with compound prediction overlay",
  },
  {
    fKey: 3,
    mode: "transform",
    label: "Transform",
    description: "Transform type per TU: DCT/ADST/FLIPADST/Identity (colour)",
  },
  {
    fKey: 4,
    mode: "reconstruction",
    label: "Reconstruction",
    description: "Reconstruction stages visualization",
  },
  {
    fKey: 5,
    mode: "loop-filter",
    label: "Loop Filter",
    description: "Deblocking + CDEF + Loop Restoration combined view",
  },
  {
    fKey: 6,
    mode: "cdef-filter",
    label: "CDEF Filter",
    description: "CDEF direction arrows and primary/secondary strength per SB",
  },
  {
    fKey: 7,
    mode: "super-res",
    label: "SuperRes Filter",
    description: "Downscaled region vs upscaled region boundary",
  },
  {
    fKey: 8,
    mode: "loop-restoration",
    label: "Loop Restoration",
    description:
      "Restoration unit type: Wiener (blue), Self-guided (green), None (grey)",
  },
  {
    fKey: 9,
    mode: "film-grain",
    label: "Film Grain Pixels",
    description: "Film grain synthesis: pre-grain vs post-grain comparison",
  },
  {
    fKey: 10,
    mode: "yuv",
    label: "YUV",
    description: "Decoded picture without any overlay",
  },
  // ── Info overlays ──────────────────────────────────────────────────────────
  {
    fKey: null,
    mode: "qp-map",
    label: "QP Map",
    description: "Per-block QP heatmap",
    isInfoOverlay: true,
  },
  {
    fKey: null,
    mode: "heat-map",
    label: "Heat Map",
    description: "Measured entropy-coded bits per pixel per block",
    isInfoOverlay: true,
  },
  {
    fKey: null,
    mode: "block-type",
    label: "Block Type",
    description: "Block/inter prediction type color map",
    isInfoOverlay: true,
  },
  {
    fKey: null,
    mode: "efficiency-map",
    label: "Efficiency",
    description: "Symbols per coded bit per block (higher = more efficient)",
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
