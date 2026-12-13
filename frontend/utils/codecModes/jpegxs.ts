import type { CodecModeEntry } from "./types";

/**
 * JPEG XS
 *
 * F1 Precinct | F2 Dequant | F3 Transform | F4 MCT | F5 NLT | F6 YUV
 */
export const JPEGXS_MODES: CodecModeEntry[] = [
  {
    fKey: 1,
    mode: "precinct",
    label: "Precinct",
    description: "Precinct boundary visualization",
  },
  {
    fKey: 2,
    mode: "dequant",
    label: "Dequant",
    description: "De-quantized wavelet coefficients",
  },
  {
    fKey: 3,
    mode: "transform",
    label: "Transform",
    description: "Wavelet transform sub-band structure",
  },
  {
    fKey: 4,
    mode: "mct",
    label: "MCT",
    description: "Multiple Component Transform visualization",
  },
  {
    fKey: 5,
    mode: "nlt",
    label: "NLT",
    description: "Non-Linear Transform — tone-mapping stages",
  },
  {
    fKey: 6,
    mode: "yuv",
    label: "YUV",
    description: "Decoded picture without any overlay",
  },
];
