import { describe, it, expect } from "vitest";
import type { GraphFrame } from "../../services/electronBridgeService";
import {
  QP_AXIS_TICKS,
  hasAnyQp,
  qpSegments,
  segmentPath,
} from "../../utils/bitrateQp";

const f = (qp: number | null): GraphFrame => ({
  frame_index: 0,
  frame_type: "P",
  size: 1,
  pts: null,
  ref_frames: null,
  temporal_id: null,
  qp,
});

describe("qpSegments", () => {
  it("is empty without any QP", () => {
    expect(qpSegments([f(null), f(null)])).toEqual([]);
    expect(qpSegments([])).toEqual([]);
  });

  it("puts points at bar centres with y flipped (QP 255 at the top)", () => {
    expect(qpSegments([f(255), f(0)])).toEqual([
      [
        { x: 0.5, y: 0 },
        { x: 1.5, y: 255 },
      ],
    ]);
  });

  it("splits at frames without QP and does not treat them as 0", () => {
    const segs = qpSegments([10, null, null, 20, 30].map(f));
    expect(segs.map((s) => s.map((p) => p.x))).toEqual([[0.5], [3.5, 4.5]]);
  });

  it("clamps out-of-range values", () => {
    expect(qpSegments([f(300), f(-5)])[0].map((p) => p.y)).toEqual([0, 255]);
  });
});

describe("segmentPath / hasAnyQp / ticks", () => {
  it("draws a lone point as a short tick", () => {
    expect(segmentPath([{ x: 2.5, y: 10 }])).toBe("M2.2 10L2.8 10");
  });
  it("joins a run", () => {
    expect(
      segmentPath([
        { x: 0.5, y: 1 },
        { x: 1.5, y: 2 },
      ]),
    ).toBe("M0.5 1L1.5 2");
  });
  it("detects whether any frame has QP, including QP 0", () => {
    expect(hasAnyQp([f(null)])).toBe(false);
    expect(hasAnyQp([f(null), f(0)])).toBe(true);
  });
  it("labels the secondary axis 0..255", () => {
    expect([...QP_AXIS_TICKS]).toEqual([0, 128, 255]);
  });
});
