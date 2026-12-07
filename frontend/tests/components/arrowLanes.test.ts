import { describe, it, expect } from "vitest";
import {
  ARROW_LABEL_HALF_HEIGHT,
  THUMBNAIL_ARROW_LANES,
  arrowAreaHeight,
  laneOffset,
} from "@/components/arrowLanes";

describe("arrowLanes", () => {
  it("puts lane n at baseOffset + n * spacingPerSlot", () => {
    const lanes = { baseOffset: 14, spacingPerSlot: 6 };
    expect([0, 1, 6].map((n) => laneOffset(lanes, n))).toEqual([14, 20, 50]);
  });

  it("reserves nothing when no frame references another", () => {
    expect(arrowAreaHeight(THUMBNAIL_ARROW_LANES, 0)).toBe(0);
  });

  it("reserves down to the bottom of the deepest lane's label chip, plus 1px", () => {
    for (const depth of [1, 6, 7]) {
      const deepestLane = laneOffset(THUMBNAIL_ARROW_LANES, depth - 1);
      expect(arrowAreaHeight(THUMBNAIL_ARROW_LANES, depth)).toBe(
        deepestLane + ARROW_LABEL_HALF_HEIGHT + 1,
      );
    }
    // #686: the default window shows ~103px under the filmstrip header; 8px top padding + 72px
    // cards + this must be what the depth-6 test clip needs (was 110 with the old 30/12 lanes).
    expect(arrowAreaHeight(THUMBNAIL_ARROW_LANES, 6)).toBe(52);
  });
});
