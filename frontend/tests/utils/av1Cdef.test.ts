/**
 * Tests for utils/av1Cdef.ts (#983): block state, colour, hover text, counts.
 */

import { describe, it, expect } from "vitest";
import {
  CDEF_SET_COLORS,
  CDEF_SKIP_COLOR,
  CDEF_UNSET_COLOR,
  cdefBlockFill,
  cdefBlockState,
  cdefBlockStatusNote,
  cdefBlockTitle,
  countCdefStates,
  formatCdefSet,
  type CdefStrengthSet,
} from "@/utils/av1Cdef";
import { cdefLegendLines } from "@/components/panels/OverlayRenderer/renderers/Av1CdefRenderer";

const sets: CdefStrengthSet[] = [
  { yPrimary: 1, ySecondary: 0, uvPrimary: 2, uvSecondary: 1 },
  { yPrimary: 15, ySecondary: 4, uvPrimary: 0, uvSecondary: 4 },
];
const block = (cdefIdx: number, skip: boolean) => ({
  x: 16,
  y: 24,
  size: 8,
  cdefIdx,
  skip,
});

describe("cdefBlockState", () => {
  it("only a non-skipped block of a unit with a set is filtered (spec 7.15.1)", () => {
    expect(cdefBlockState(block(0, false))).toBe("filtered");
    expect(cdefBlockState(block(7, false))).toBe("filtered");
    expect(cdefBlockState(block(0, true))).toBe("skip");
    expect(cdefBlockState(block(-1, true))).toBe("unset");
    // -1 wins over skip: the unit coded nothing at all.
    expect(cdefBlockState(block(-1, false))).toBe("unset");
  });
});

describe("cdefBlockFill", () => {
  it("one solid colour per set index 0-7, grey for skipped, dark grey for unset", () => {
    for (let i = 0; i < 8; i++) {
      expect(cdefBlockFill(block(i, false))).toBe(CDEF_SET_COLORS[i]);
    }
    expect(new Set(CDEF_SET_COLORS).size).toBe(8);
    expect(cdefBlockFill(block(3, true))).toBe(CDEF_SKIP_COLOR);
    expect(cdefBlockFill(block(-1, true))).toBe(CDEF_UNSET_COLOR);
    expect(CDEF_SET_COLORS).not.toContain(CDEF_SKIP_COLOR);
    expect(CDEF_SET_COLORS).not.toContain(CDEF_UNSET_COLOR);
    for (const c of [...CDEF_SET_COLORS, CDEF_SKIP_COLOR, CDEF_UNSET_COLOR]) {
      expect(c).toMatch(/^rgb\(\d+, \d+, \d+\)$/);
    }
  });
});

describe("cdefBlockTitle", () => {
  it("names the set and its strengths, and whether the block is filtered", () => {
    expect(cdefBlockTitle(block(1, false), sets)).toBe(
      "Block (16, 24)\nStrength set 1 (Y 15/4, UV 0/4)\nFiltered",
    );
    expect(cdefBlockTitle(block(0, true), sets)).toBe(
      "Block (16, 24)\nStrength set 0 (Y 1/0, UV 2/1)\nSkipped: not filtered",
    );
    expect(cdefBlockTitle(block(-1, true), sets)).toBe(
      "Block (16, 24)\nNo strength set: every block of its 64x64 unit is skipped\nNot filtered",
    );
  });

  it("never claims a direction (#983)", () => {
    for (const b of [block(0, false), block(1, true), block(-1, true)]) {
      expect(cdefBlockTitle(b, sets)).not.toMatch(/Direction/i);
    }
  });

  it("an index past the frame's sets still names the index, without strengths", () => {
    expect(cdefBlockTitle(block(5, false), sets)).toBe(
      "Block (16, 24)\nStrength set 5\nFiltered",
    );
    expect(cdefBlockTitle(block(5, true), [])).toBe(
      "Block (16, 24)\nStrength set 5\nSkipped: not filtered",
    );
  });
});

describe("countCdefStates / formatCdefSet / cdefBlockStatusNote", () => {
  it("counts each state", () => {
    expect(countCdefStates([])).toEqual({ filtered: 0, skip: 0, unset: 0 });
    expect(
      countCdefStates([
        block(0, false),
        block(1, false),
        block(1, true),
        block(-1, true),
        block(-1, true),
      ]),
    ).toEqual({ filtered: 2, skip: 1, unset: 2 });
  });

  it("formats luma and chroma primary/secondary", () => {
    expect(formatCdefSet(sets[1])).toBe("Y 15/4, UV 0/4");
  });

  it("explains partial and unavailable, nothing for complete", () => {
    expect(cdefBlockStatusNote("complete")).toBeNull();
    expect(cdefBlockStatusNote("partial")).toMatch(/part-way/);
    expect(cdefBlockStatusNote("unavailable")).toMatch(/unavailable/);
  });
});

describe("F6 overlay legend (cdefLegendLines)", () => {
  const cdef = {
    width: 64,
    height: 64,
    blockSize: 8,
    damping: 5,
    cdefBits: 1,
    strengths: sets,
    blocks: [],
    provenance: "verified",
  };

  it("one swatch line per set, then skipped and unset, and says the direction is not available", () => {
    const lines = cdefLegendLines({ ...cdef, blockStatus: "complete" });
    expect(lines.map((l) => l.text)).toEqual([
      "CDEF damping 5, 2 set(s)",
      "Set 0: Y 1/0, UV 2/1",
      "Set 1: Y 15/4, UV 0/4",
      "Clear: skipped (not filtered)",
      "No set in 64x64 (not filtered)",
      "Direction: not available",
    ]);
    expect(lines.map((l) => l.color)).toEqual([
      null,
      CDEF_SET_COLORS[0],
      CDEF_SET_COLORS[1],
      null,
      "rgba(0, 0, 0, 0.6)",
      null,
    ]);
  });

  it("adds the partial / unavailable note", () => {
    for (const status of ["partial", "unavailable"] as const) {
      const texts = cdefLegendLines({ ...cdef, blockStatus: status }).map(
        (l) => l.text,
      );
      expect(texts).toContain(cdefBlockStatusNote(status));
      expect(texts).toHaveLength(7);
    }
  });
});
