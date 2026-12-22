import type { CodecModeEntry } from "./types";

/**
 * VVC / H.266
 *
 * F1 Dual Tree | F2 Coding Flow | F3 Predictions | F4 Transform
 * F5 Reconstruction | F6 Inverse Map | F7 Loop Filter | F8 SAO
 * F9 Adaptive Filter (ALF) | F10 YUV
 * Info overlays: QP Map, Heat Map, Inter Memory Reads, PU Type, Ref Indices
 */
export const VVC_MODES: CodecModeEntry[] = [
  {
    fKey: 1,
    mode: "dual-tree",
    label: "Dual Tree",
    description: "Luma (blue) and chroma (red) partition trees side-by-side",
  },
  {
    fKey: 2,
    mode: "coding-flow",
    label: "Coding Flow",
    description: "CTU / CU partition tree",
  },
  {
    fKey: 3,
    mode: "prediction",
    label: "Predictions",
    description:
      "Includes CCLM, MRLP, IBC, geometric partition mode (GPM) arrows",
  },
  {
    fKey: 4,
    mode: "transform",
    label: "Transform",
    description: "MTS / LFNST transform type per TU",
  },
  {
    fKey: 5,
    mode: "reconstruction",
    label: "Reconstruction",
    description: "Reconstruction stages including LMCS remapping",
  },
  {
    fKey: 6,
    mode: "inverse-map",
    label: "Inverse Map",
    description: "LMCS inverse-mapping function visualized per luma CTU",
  },
  {
    fKey: 7,
    mode: "loop-filter",
    label: "Loop Filter",
    description: "Deblocking boundary strength",
  },
  {
    fKey: 8,
    mode: "sao",
    label: "SAO",
    description: "SAO type per CTU",
  },
  {
    fKey: 9,
    mode: "adaptive-filter",
    label: "Adaptive Filter",
    description: "ALF — filtered blocks (blue) vs unfiltered (grey)",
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
    description: "Per-block bit-cost heatmap",
    isInfoOverlay: true,
  },
  {
    fKey: null,
    mode: "inter-memory",
    label: "Inter Mem",
    description: "Inter prediction memory access frequency heatmap",
    isInfoOverlay: true,
  },
  {
    fKey: null,
    mode: "pu-type",
    label: "PU Type",
    description: "CU prediction mode color map (INTRA/INTER/SKIP/IBC/PALETTE)",
    isInfoOverlay: true,
  },
  {
    fKey: null,
    mode: "reference-indices",
    label: "Ref Indices",
    description: "Coded ref_idx_l0 / ref_idx_l1 per coding unit",
    isInfoOverlay: true,
  },
];
