/**
 * Colour scale of the A/B difference map (CompareWorkspace's DiffOverlay) and the legend stops
 * drawn from the same function (#715: the legend was a hard-coded black "Low" and white "High"
 * swatch while the map is blue -> yellow -> red, so the legend could not be used to read it).
 */

function lerp(a: number, b: number, t: number) {
  return a + (b - a) * Math.max(0, Math.min(1, t));
}

/** Fill for one map cell: |delta| / maxDelta from blue-green (0) through yellow (0.5) to red (1),
 *  more opaque as the difference grows. `maxDelta` 0 (no difference anywhere) is one flat blue. */
/** Alpha with at most 3 decimals: a canonical string, so a legend swatch and a map cell for the
 *  same value compare equal after the browser normalises the colour. */
const alpha = (a: number) => Number(a.toFixed(3));

export function diffColor(delta: number, maxDelta: number): string {
  if (maxDelta === 0) return "rgba(0,100,200,0.25)";
  const t = Math.min(1, Math.abs(delta) / maxDelta);
  if (t < 0.5) {
    const r = Math.round(lerp(0, 255, t * 2));
    const g = Math.round(lerp(100, 220, t * 2));
    return `rgba(${r},${g},20,${alpha(0.3 + t * 0.5)})`;
  }
  const g = Math.round(lerp(220, 0, (t - 0.5) * 2));
  return `rgba(255,${g},0,${alpha(0.55 + (t - 0.5) * 0.45)})`;
}

export interface DiffLegendStop {
  /** |difference| this swatch stands for. */
  value: number;
  /** `diffColor(value, maxDelta)`: exactly the fill of a map cell with this difference. */
  color: string;
}

/** `count` evenly spaced stops from 0 to `maxDelta` (one stop when `maxDelta` is 0). */
export function diffLegendStops(maxDelta: number, count = 5): DiffLegendStop[] {
  if (!(maxDelta > 0)) return [{ value: 0, color: diffColor(0, 0) }];
  return Array.from({ length: count }, (_, i) => {
    const value = (maxDelta * i) / (count - 1);
    return { value, color: diffColor(value, maxDelta) };
  });
}

/** Legend label for a stop: whole numbers above 10, one decimal below. */
export function formatDiffValue(value: number, maxDelta: number): string {
  return maxDelta >= 10 ? Math.round(value).toString() : value.toFixed(1);
}
