import type { CodecModeEntry } from "./types";

/**
 * AVS3
 *
 * F1 Coding Flow | F2 Predictions | F3 Transform | F4 Reconstruction
 * F5 Loop Filter | F6 SAO | F7 ESAO | F8 CCSAO | F9 YUV
 */
export const AVS3_MODES: CodecModeEntry[] = [
  {
    fKey: 1,
    mode: "coding-flow",
    label: "Coding Flow",
    description: "CTU / CU partition tree (similar to HEVC)",
  },
  {
    fKey: 2,
    mode: "prediction",
    label: "Predictions",
    description: "Intra / inter prediction modes",
  },
  {
    fKey: 3,
    mode: "transform",
    label: "Transform",
    description: "Transform block boundaries",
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
    description: "Deblocking filter boundaries",
  },
  {
    fKey: 6,
    mode: "sao",
    label: "SAO",
    description: "SAO type per CTU",
  },
  {
    fKey: 7,
    mode: "esao",
    label: "ESAO",
    description: "Enhanced SAO — AVS3-specific adaptive offset",
  },
  {
    fKey: 8,
    mode: "ccsao",
    label: "CCSAO",
    description: "Cross-Component SAO — chroma adaptive offset from luma",
  },
  {
    fKey: 9,
    mode: "yuv",
    label: "YUV",
    description: "Decoded picture without any overlay",
  },
  {
    fKey: null,
    mode: "qp-map",
    label: "QP Map",
    description: "Per-block QP heatmap",
    isInfoOverlay: true,
  },
];
