import type { CodecModeEntry } from "./types";

/**
 * VC-3 / DNxHD
 *
 * F1 Segment | F2 QP Map
 */
export const VC3_MODES: CodecModeEntry[] = [
  {
    fKey: 1,
    mode: "segment",
    label: "Segment",
    description: "DNxHD macroblock grid with bit-cost heatmap",
  },
  {
    fKey: null,
    mode: "qp-map",
    label: "QP Map",
    description: "Per-macroblock QP heatmap",
    isInfoOverlay: true,
  },
];
