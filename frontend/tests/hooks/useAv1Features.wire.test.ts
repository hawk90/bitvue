/**
 * useAv1Features' wire -> camelCase translation of the CDEF section (#983).
 */
import { describe, it, expect } from "vitest";
import { wireToAv1FeaturesData } from "@/hooks/useAv1Features";
import type { Av1FeaturesWireResult } from "@/services/electronBridgeService";

const wire: Av1FeaturesWireResult = {
  frame_index: 1,
  cdef: {
    width: 320,
    height: 240,
    block_size: 8,
    damping: 4,
    cdef_bits: 1,
    strengths: [
      { y_primary: 1, y_secondary: 0, uv_primary: 3, uv_secondary: 2 },
      { y_primary: 7, y_secondary: 4, uv_primary: 5, uv_secondary: 1 },
    ],
    blocks: [
      { x: 0, y: 0, size: 8, cdef_idx: 1, skip: false },
      { x: 8, y: 0, size: 8, cdef_idx: -1, skip: true },
    ],
    block_status: "partial",
    provenance: "unverified",
  },
  loop_restoration: null,
  film_grain: null,
  super_resolution: null,
};

describe("wireToAv1FeaturesData (CDEF)", () => {
  it("keeps every field, each in its own camelCase field", () => {
    expect(wireToAv1FeaturesData(wire).cdef).toEqual({
      width: 320,
      height: 240,
      blockSize: 8,
      damping: 4,
      cdefBits: 1,
      strengths: [
        { yPrimary: 1, ySecondary: 0, uvPrimary: 3, uvSecondary: 2 },
        { yPrimary: 7, ySecondary: 4, uvPrimary: 5, uvSecondary: 1 },
      ],
      blocks: [
        { x: 0, y: 0, size: 8, cdefIdx: 1, skip: false },
        { x: 8, y: 0, size: 8, cdefIdx: -1, skip: true },
      ],
      blockStatus: "partial",
      provenance: "unverified",
    });
  });

  it("a frame without CDEF has no cdef section", () => {
    expect(wireToAv1FeaturesData({ ...wire, cdef: null }).cdef).toBeUndefined();
  });
});
