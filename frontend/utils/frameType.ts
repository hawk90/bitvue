/**
 * Single mapping from a frame's reported type to the visual "kind" every frame-type color uses
 * (Timeline bars, Filmstrip cards, Frame Sizes bars, badges, ...). Three call sites used to map
 * the type to a class on their own -- `getFrameTypeColorClass` (exact `I/KEY/INTRA`, `P/INTER`,
 * `B`), the Timeline's `getFrameBarClass` (`startsWith("b")`, no `INTRA`) and the badges
 * (`frame-type-${type.toLowerCase()}`, so `KEY`/`INTER`/`INTRA` hit classes that did not exist) --
 * so the same frame could be colored differently depending on the widget.
 */

export type FrameKind = "i" | "p" | "b" | "switch" | "unknown";

/** Reported frame type (any case, e.g. "I", "KEY", "inter", "B_REF") to its color kind. */
export function frameKind(frameType: string | null | undefined): FrameKind {
  const type = (frameType ?? "").trim().toUpperCase();
  if (type === "SW" || type === "SWITCH") return "switch";
  if (
    type === "I" ||
    type === "IO" ||
    type === "INTRA_ONLY" ||
    type === "IDR" ||
    type === "CRA" ||
    type === "BLA" ||
    type === "GDR" ||
    type === "IRAP" ||
    type === "KEY" ||
    type === "INTRA" ||
    type === "SI"
  ) {
    return "i";
  }
  if (type === "P" || type === "P_FRAME" || type === "INTER" || type === "SP") {
    return "p";
  }
  if (
    type === "B" ||
    type === "BFRAME" ||
    type.startsWith("B_") ||
    type.startsWith("B-")
  ) {
    return "b";
  }
  return "unknown";
}

/** CSS class for a frame type under a class family, e.g. `frameKindClass("frame", "KEY")` →
 * `"frame-i"`, `frameKindClass("timeline-bar", "P")` → `"timeline-bar-p"`. */
export function frameKindClass(
  prefix: string,
  frameType: string | null | undefined,
): string {
  return `${prefix}-${frameKind(frameType)}`;
}

/** Display order of the kinds in legends and counters. */
export const FRAME_KINDS: readonly FrameKind[] = [
  "i",
  "p",
  "b",
  "switch",
  "unknown",
];

/**
 * The one place a frame type turns into a color (#707): the theme's `--frame-<kind>` variable,
 * so every panel paints the same type the same color and follows the light/dark theme. Use this
 * in DOM/SVG styles; a canvas cannot resolve `var()`, so canvas code uses
 * `resolveFrameTypeColor`.
 */
export function frameTypeColor(frameType: string | null | undefined): string {
  return `var(--frame-${frameKind(frameType)})`;
}

/** Dark-theme values of `--frame-<kind>` (theme/colors.css), used when no stylesheet is loaded. */
export const FRAME_KIND_FALLBACK_COLORS: Readonly<Record<FrameKind, string>> = {
  i: "#e03131",
  p: "#2da44e",
  b: "#1f7ad9",
  switch: "#d4a717",
  unknown: "#666",
};

/**
 * `frameTypeColor` resolved to a concrete color for canvas drawing: the current theme's value of
 * `--frame-<kind>` on the document root, or the dark-theme value when the variable is not set.
 */
export function resolveFrameTypeColor(
  frameType: string | null | undefined,
): string {
  const kind = frameKind(frameType);
  const value =
    typeof document === "undefined"
      ? ""
      : getComputedStyle(document.documentElement)
          .getPropertyValue(`--frame-${kind}`)
          .trim();
  return value || FRAME_KIND_FALLBACK_COLORS[kind];
}
