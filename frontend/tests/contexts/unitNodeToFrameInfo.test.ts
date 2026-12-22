import { describe, it, expect } from "vitest";
import { unitNodeToFrameInfo } from "@/contexts/FileStateContext";
import type { BridgeUnitNode } from "@/services/bridge/stream";

const unit = (over: Partial<BridgeUnitNode> = {}): BridgeUnitNode =>
  ({
    key: null,
    unit_type: "Frame",
    offset: 0,
    size: 100,
    frame_index: 0,
    frame_type: "I",
    pts: 0,
    dts: null,
    display_name: "Frame",
    children: [],
    qp_avg: null,
    ...over,
  }) as BridgeUnitNode;

describe("unitNodeToFrameInfo qp_avg (#614)", () => {
  it("carries the indexer's base_q_idx through to FrameInfo.qp_avg", () => {
    expect(unitNodeToFrameInfo(unit({ qp_avg: 85 })).qp_avg).toBe(85);
  });

  it("keeps a QP of 0 (a real base_q_idx) and leaves it absent when there is none", () => {
    expect(unitNodeToFrameInfo(unit({ qp_avg: 0 })).qp_avg).toBe(0);
    expect(unitNodeToFrameInfo(unit({ qp_avg: null })).qp_avg).toBeUndefined();
  });
});

// H.264 units carry POC and display order (no timestamps), mark IDR pictures, and a frame of two
// field pictures has its fields as TOP_FIELD / BOTTOM_FIELD children.
describe("unitNodeToFrameInfo for H.264 units", () => {
  it("takes POC and display order from the unit; an IDR is a key frame", () => {
    const f = unitNodeToFrameInfo(
      unit({
        frame_index: 3,
        frame_type: "IDR",
        pts: null,
        poc: 0,
        display_order: 5,
      }),
    );
    expect(f.poc).toBe(0);
    expect(f.display_order).toBe(5);
    expect(f.coding_order).toBe(3);
    expect(f.key_frame).toBe(true);
    expect(f.pts).toBeUndefined();
  });

  it("leaves POC and display order absent when the unit has none (AV1)", () => {
    const f = unitNodeToFrameInfo(unit());
    expect(f.poc).toBeUndefined();
    expect(f.display_order).toBeUndefined();
    expect(f.fields).toBeUndefined();
    expect(unitNodeToFrameInfo(unit({ frame_type: "P" })).key_frame).toBe(
      false,
    );
  });

  it("a field pair lists both fields in decoding order", () => {
    const field = (
      unit_type: string,
      frame_type: string,
      poc: number,
      offset: number,
    ) =>
      ({
        ...unit({ unit_type, frame_type, offset, size: 40, frame_index: null }),
        poc,
      }) as BridgeUnitNode;
    const f = unitNodeToFrameInfo(
      unit({
        frame_type: "I",
        poc: 0,
        children: [
          field("BOTTOM_FIELD", "I", 1, 0),
          field("TOP_FIELD", "P", 0, 40),
          field("SLICE", "P", 0, 60),
        ],
      }),
    );
    expect(f.fields).toEqual([
      { parity: "bottom", frame_type: "I", poc: 1, offset: 0, size: 40 },
      { parity: "top", frame_type: "P", poc: 0, offset: 40, size: 40 },
    ]);
  });
});

// H.265 units: an IRAP picture labelled IDR / CRA / BLA is a key frame, and the picture's NAL unit
// type comes with the unit.
describe("unitNodeToFrameInfo for H.265 units", () => {
  it.each([
    ["CRA", "CRA_NUT", true],
    ["BLA", "BLA_W_RADL", true],
    ["IDR", "IDR_N_LP", true],
    ["B", "RASL_N", false],
    ["P", "TRAIL_R", false],
  ])("%s (%s): key frame %s", (frame_type, picture_type, key) => {
    const f = unitNodeToFrameInfo({
      ...unit({ frame_type, poc: 4, display_order: 2 }),
      picture_type,
    } as BridgeUnitNode);
    expect(f.key_frame).toBe(key);
    expect(f.picture_type).toBe(picture_type);
  });

  it("leaves the picture type absent for other codecs", () => {
    expect(unitNodeToFrameInfo(unit()).picture_type).toBeUndefined();
  });
});

// H.266 units: IDR / CRA, and a GDR picture that is its own recovery point ("GDR"), are key
// frames; a GDR picture with a later recovery point is typed by its slices and is not.
describe("unitNodeToFrameInfo for H.266 units", () => {
  it.each([
    ["IDR", "IDR_W_RADL", true],
    ["IDR", "IDR_N_LP", true],
    ["CRA", "CRA_NUT", true],
    ["GDR", "GDR_NUT", true],
    ["P", "GDR_NUT", false],
    ["I", "GDR_NUT", true],
    ["B", "RASL_NUT", false],
    ["B", "STSA_NUT", false],
    ["?", "TRAIL_NUT", false],
  ])("%s (%s): key frame %s", (frame_type, picture_type, key) => {
    const f = unitNodeToFrameInfo({
      ...unit({ frame_type, poc: 4, display_order: 2 }),
      picture_type,
    } as BridgeUnitNode);
    expect(f.key_frame).toBe(key);
    expect(f.picture_type).toBe(picture_type);
  });
});
