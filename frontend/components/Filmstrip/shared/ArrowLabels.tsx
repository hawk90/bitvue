/**
 * The selected frame's reference-arrow labels, shared by ThumbnailsView and
 * VirtualizedThumbnailsView. Rendered after every arrow `<path>` so a label paints above every line
 * (see `.thumbnail-arrows-overlay .arrow-label` in ThumbnailsView.css).
 *
 * Positions come from `layoutArrowLabels` (#981): labels on nearby lanes no longer overlap, a label
 * that does not fit is cut with `…`, and every label carries its full text as a hover tooltip.
 */

import { memo, useMemo } from "react";
import type { ArrowData } from "../../usePreRenderedArrows";
import { ARROW_LABEL_HALF_HEIGHT } from "../../arrowLanes";
import { layoutArrowLabels } from "../../arrowLabelLayout";

interface ArrowLabelsProps {
  arrows: readonly ArrowData[];
  currentFrameIndex: number;
}

export const ArrowLabels = memo(function ArrowLabels({
  arrows,
  currentFrameIndex,
}: ArrowLabelsProps) {
  const visible = useMemo(
    () => arrows.filter((a) => a.sourceFrameIndex === currentFrameIndex),
    [arrows, currentFrameIndex],
  );
  const placements = useMemo(
    () =>
      layoutArrowLabels(
        visible.map((a) => ({
          label: a.label,
          sourceX: a.sourceX,
          targetX: a.targetX,
          labelY: a.labelY,
          preferredX: a.labelX,
        })),
      ),
    [visible],
  );

  return (
    <>
      {visible.map((arrow, i) => {
        const p = placements[i]!;
        if (p.x === null) return null;
        return (
          <g
            key={`label-${arrow.sourceFrameIndex}-${arrow.targetFrameIndex}-${arrow.slotIndex}`}
            className="arrow-label"
            data-target-frame={arrow.targetFrameIndex}
            // The overlay SVG ignores the pointer; the label takes it back so its tooltip shows.
            style={{ pointerEvents: "auto" }}
          >
            <title>{`Frame ${arrow.sourceFrameIndex} → frame ${arrow.targetFrameIndex}: ${p.title.split(",").join(", ")}`}</title>
            {/* Background chip: hides the line's run behind the label instead of striking it
                through. */}
            <rect
              x={p.x - p.width / 2}
              y={arrow.labelY - ARROW_LABEL_HALF_HEIGHT}
              width={p.width}
              height={ARROW_LABEL_HALF_HEIGHT * 2}
              style={{ fill: "var(--bg-app)" }}
              opacity={0.95}
            />
            <text
              x={p.x}
              y={arrow.labelY}
              fill={arrow.color}
              fontSize="9"
              fontFamily="monospace"
              fontWeight="600"
              opacity={0.7}
              textAnchor="middle"
              dominantBaseline="middle"
            >
              {p.text}
            </text>
          </g>
        );
      })}
    </>
  );
});
