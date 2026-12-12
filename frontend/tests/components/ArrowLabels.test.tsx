/**
 * The filmstrip's reference-arrow labels (#981): only the selected frame's, laid out without
 * overlap, each with its full slot list as a tooltip.
 */
import { describe, it, expect } from "vitest";
import { render } from "@testing-library/react";
import { ArrowLabels } from "../../components/Filmstrip/shared/ArrowLabels";
import type { ArrowData } from "../../components/usePreRenderedArrows";

function arrowData(
  source: number,
  target: number,
  slotIndex: number,
  label: string,
  sourceX: number,
  targetX: number,
): ArrowData {
  return {
    sourceFrameIndex: source,
    targetFrameIndex: target,
    slotIndex,
    label,
    color: "#2a2",
    pathData: "",
    sourceX,
    sourceY: 80,
    targetX,
    labelX: (sourceX + targetX) / 2,
    labelY: 80 + 14 + slotIndex * 6,
  };
}

// Frame 4 (x=450) -> frames 3, 1, 0, as on the #981 screenshot; frame 5 has its own arrow.
const arrows: ArrowData[] = [
  arrowData(4, 3, 0, "REF0", 450, 300),
  arrowData(4, 1, 1, "REF1,REF2,REF4,REF6", 456, 0),
  arrowData(4, 0, 2, "REF3,REF5", 462, -150),
  arrowData(5, 4, 0, "REF0", 600, 450),
];

function renderLabels(currentFrameIndex: number) {
  return render(
    <svg>
      <ArrowLabels arrows={arrows} currentFrameIndex={currentFrameIndex} />
    </svg>,
  );
}

describe("ArrowLabels", () => {
  it("draws only the selected frame's labels, compacted", () => {
    const { container } = renderLabels(4);
    const texts = [...container.querySelectorAll(".arrow-label text")].map(
      (t) => t.textContent,
    );
    expect(texts).toEqual(["REF0", "REF1,2,4,6", "REF3,5"]);
  });

  it("each label has its full slot list as a tooltip and takes the pointer for it", () => {
    const { container } = renderLabels(4);
    const groups = [...container.querySelectorAll<SVGGElement>(".arrow-label")];
    expect(groups.map((g) => g.querySelector("title")!.textContent)).toEqual([
      "Frame 4 → frame 3: REF0",
      "Frame 4 → frame 1: REF1, REF2, REF4, REF6",
      "Frame 4 → frame 0: REF3, REF5",
    ]);
    for (const g of groups) expect(g.style.pointerEvents).toBe("auto");
  });

  it("chips on nearby lanes do not overlap", () => {
    const { container } = renderLabels(4);
    const rects = [...container.querySelectorAll(".arrow-label rect")].map(
      (r) => ({
        left: Number(r.getAttribute("x")),
        right: Number(r.getAttribute("x")) + Number(r.getAttribute("width")),
        top: Number(r.getAttribute("y")),
        bottom: Number(r.getAttribute("y")) + Number(r.getAttribute("height")),
      }),
    );
    expect(rects).toHaveLength(3);
    for (let a = 0; a < rects.length; a++) {
      for (let b = a + 1; b < rects.length; b++) {
        const A = rects[a]!;
        const B = rects[b]!;
        const verticalMeet = A.top < B.bottom && B.top < A.bottom;
        const horizontalMeet = A.left < B.right && B.left < A.right;
        expect(verticalMeet && horizontalMeet, `${a} vs ${b}`).toBe(false);
      }
    }
  });

  it("another frame shows its own labels; a frame without references shows none", () => {
    expect(
      renderLabels(5).container.querySelectorAll(".arrow-label"),
    ).toHaveLength(1);
    expect(
      renderLabels(0).container.querySelectorAll(".arrow-label"),
    ).toHaveLength(0);
  });
});
