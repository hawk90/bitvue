/**
 * Filmstrip reference-arrow label layout (#981): labels on nearby lanes never overlap, stay on their
 * own arrow's run, and a label without room is cut (`…`) or dropped with its full text kept for
 * the tooltip.
 */
import { describe, it, expect } from "vitest";
import {
  layoutArrowLabels,
  compactArrowLabel,
  labelChipWidth,
  type ArrowLabelInput,
  type ArrowLabelPlacement,
} from "../../components/arrowLabelLayout";
import {
  ARROW_LABEL_HALF_HEIGHT,
  THUMBNAIL_ARROW_LANES,
  laneOffset,
} from "../../components/arrowLanes";

const CARD_BOTTOM = 80;

/** Arrow from `sourceX` to `targetX` on lane `lane`, label preferred at the run's midpoint. */
function arrow(
  label: string,
  sourceX: number,
  targetX: number,
  lane: number,
): ArrowLabelInput {
  return {
    label,
    sourceX,
    targetX,
    labelY: CARD_BOTTOM + laneOffset(THUMBNAIL_ARROW_LANES, lane),
    preferredX: (sourceX + targetX) / 2,
  };
}

/** Every invariant the layout promises, for any input. */
function expectValidLayout(
  inputs: ArrowLabelInput[],
  out: ArrowLabelPlacement[],
): void {
  expect(out).toHaveLength(inputs.length);
  const boxes = out.map((p, i) =>
    p.x === null
      ? null
      : {
          left: p.x - p.width / 2,
          right: p.x + p.width / 2,
          y: inputs[i]!.labelY,
        },
  );
  out.forEach((p, i) => {
    const input = inputs[i]!;
    expect(p.title).toBe(input.label);
    if (p.x === null) {
      expect(p.text).toBe("");
      return;
    }
    expect(p.width).toBeCloseTo(labelChipWidth(p.text));
    expect(p.text).not.toMatch(/NaN|undefined/);
    // On its own run.
    const lo = Math.min(input.sourceX, input.targetX);
    const hi = Math.max(input.sourceX, input.targetX);
    expect(boxes[i]!.left).toBeGreaterThanOrEqual(lo - 1e-9);
    expect(boxes[i]!.right).toBeLessThanOrEqual(hi + 1e-9);
  });
  // No two chips whose vertical extents meet overlap horizontally.
  for (let a = 0; a < boxes.length; a++) {
    for (let b = a + 1; b < boxes.length; b++) {
      const A = boxes[a];
      const B = boxes[b];
      if (!A || !B) continue;
      if (Math.abs(A.y - B.y) >= 2 * ARROW_LABEL_HALF_HEIGHT) continue;
      const overlap = Math.min(A.right, B.right) - Math.max(A.left, B.left);
      expect(overlap, `labels ${a} and ${b}`).toBeLessThanOrEqual(0);
    }
  }
}

describe("compactArrowLabel", () => {
  it.each([
    ["REF1,REF2,REF4,REF6", "REF1,2,4,6"],
    ["REF3,REF5", "REF3,5"],
    ["REF0", "REF0"],
    ["SLOT2,SLOT7", "SLOT2,7"],
    // Different prefixes or non-numbered names are left as they are.
    ["REF1,SLOT2", "REF1,SLOT2"],
    ["LAST,GOLDEN", "LAST,GOLDEN"],
    ["", ""],
  ])("%s -> %s", (label, compact) => {
    expect(compactArrowLabel(label)).toBe(compact);
  });
});

describe("layoutArrowLabels", () => {
  it("no arrows: no placements", () => {
    expect(layoutArrowLabels([])).toEqual([]);
  });

  it("one arrow with room: compact text at its midpoint, full label as title", () => {
    const [p] = layoutArrowLabels([arrow("REF1,REF2", 400, 100, 0)]);
    expect(p).toEqual({
      x: 250,
      text: "REF1,2",
      width: labelChipWidth("REF1,2"),
      title: "REF1,REF2",
    });
  });

  it("the #981 frame-4 case at 900x600: three nested runs, no overlap", () => {
    // Frame 4 at x=450 refers to frame 3 (300), frame 1 (0) and frame 0 (-150, scrolled off).
    const inputs = [
      arrow("REF0", 450, 300, 0),
      arrow("REF1,REF2,REF4,REF6", 456, 0, 1),
      arrow("REF3,REF5", 462, -150, 2),
    ];
    const out = layoutArrowLabels(inputs);
    expectValidLayout(inputs, out);
    expect(out.map((p) => p.text)).toEqual(["REF0", "REF1,2,4,6", "REF3,5"]);
    // The near label keeps its midpoint; the others moved off each other.
    expect(out[0]!.x).toBe(375);
  });

  it("adjacent lanes with the same midpoint are pushed apart", () => {
    const inputs = [arrow("REF0", 500, 0, 0), arrow("REF1", 500, 0, 1)];
    const out = layoutArrowLabels(inputs);
    expectValidLayout(inputs, out);
    expect(out[0]!.x).toBe(250);
    expect(out[1]!.x).not.toBe(250);
  });

  it("lanes far enough apart may share a midpoint", () => {
    // Lane 0 and lane 3 are 18px apart, more than one chip height (14px).
    const inputs = [arrow("REF0", 500, 0, 0), arrow("REF1", 500, 0, 3)];
    const out = layoutArrowLabels(inputs);
    expect(out[0]!.x).toBe(250);
    expect(out[1]!.x).toBe(250);
  });

  it("a run too short for the full label gets a cut label ending in …", () => {
    // 50px run: room for (42 - 6) / 5.5 = 6 characters.
    const [p] = layoutArrowLabels([arrow("REF1,REF2,REF4,REF6", 100, 50, 0)]);
    expect(p!.text).toBe("REF1,…");
    expect(p!.title).toBe("REF1,REF2,REF4,REF6");
    expect(p!.x).toBe(75);
  });

  it("a run with no room at all drops the label but keeps its title", () => {
    const [p] = layoutArrowLabels([arrow("REF3,REF5", 100, 90, 0)]);
    expect(p).toEqual({ x: null, text: "", width: 0, title: "REF3,REF5" });
  });

  it("seven references in a narrow strip (AV1 maximum): valid layout", () => {
    const inputs = [0, 1, 2, 3, 4, 5, 6].map((lane) =>
      arrow(`REF${lane}`, 200 + lane * 6, 200 - (lane + 1) * 40, lane),
    );
    const out = layoutArrowLabels(inputs);
    expectValidLayout(inputs, out);
    expect(out.filter((p) => p.x !== null).length).toBeGreaterThan(3);
  });

  it("forward and backward runs of one frame: valid layout", () => {
    const inputs = [
      arrow("REF0", 300, 150, 0),
      arrow("REF4", 294, 450, 0),
      arrow("REF1,REF2", 306, 0, 1),
      arrow("REF5,REF6", 288, 600, 1),
    ];
    expectValidLayout(inputs, layoutArrowLabels(inputs));
  });

  it("random layouts keep every invariant", () => {
    // Deterministic LCG so a failure reproduces.
    let seed = 981;
    const rand = () => {
      seed = (seed * 1103515245 + 12345) % 2 ** 31;
      return seed / 2 ** 31;
    };
    for (let run = 0; run < 300; run++) {
      const source = 100 + rand() * 800;
      const n = 1 + Math.floor(rand() * 7);
      const inputs = Array.from({ length: n }, (_, lane) => {
        const slots = 1 + Math.floor(rand() * 4);
        const label = Array.from(
          { length: slots },
          (_, k) => `REF${lane + k}`,
        ).join(",");
        const target = source + (rand() < 0.8 ? -1 : 1) * (5 + rand() * 600);
        return arrow(label, source, target, lane);
      });
      expectValidLayout(inputs, layoutArrowLabels(inputs));
    }
  });
});
