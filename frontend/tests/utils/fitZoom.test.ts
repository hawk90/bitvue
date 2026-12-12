/**
 * computeFitZoom (#952): the zoom at which the whole picture fits the player area.
 */
import { describe, it, expect } from "vitest";
import { computeFitZoom } from "@/utils/fitZoom";

const MIN = 0.25;
const MAX = 4;
const fit = (cw: number, ch: number, fw: number, fh: number) =>
  computeFitZoom(
    { width: cw, height: ch },
    { width: fw, height: fh },
    MIN,
    MAX,
  );

describe("computeFitZoom", () => {
  it("the default window: 320x240 in the 957x232 area fits by height (was cut by 8px at 100%)", () => {
    expect(fit(957, 232, 320, 240)).toBeCloseTo(232 / 240, 10);
  });

  it("the 900x600 window: 320x240 in a 672x102 area", () => {
    expect(fit(672, 102, 320, 240)).toBeCloseTo(102 / 240, 10);
  });

  it("limited by width for a wide picture in a tall area", () => {
    expect(fit(600, 1000, 1920, 1080)).toBeCloseTo(600 / 1920, 10);
  });

  it("odd aspect ratios: a 1-pixel-tall strip and a 1-pixel-wide column", () => {
    expect(fit(2000, 600, 4096, 1)).toBeCloseTo(2000 / 4096, 10);
    expect(fit(800, 600, 1, 4096)).toBe(MIN); // 600/4096 < MIN
    expect(fit(800, 600, 1, 300)).toBe(2);
  });

  it("exactly fitting picture is 100%", () => {
    expect(fit(640, 360, 640, 360)).toBe(1);
  });

  it("a tiny picture is enlarged, up to the maximum zoom", () => {
    expect(fit(960, 540, 16, 16)).toBe(MAX);
    expect(fit(960, 540, 320, 180)).toBe(3);
  });

  it("a huge picture in a small area stops at the minimum zoom", () => {
    expect(fit(300, 200, 7680, 4320)).toBe(MIN);
  });

  it("the result always fits (or is clamped) -- property over many sizes", () => {
    for (const cw of [1, 37, 102, 640, 1913])
      for (const ch of [1, 55, 232, 720])
        for (const fw of [1, 16, 320, 1919, 8192])
          for (const fh of [1, 9, 240, 1080, 4320]) {
            const z = fit(cw, ch, fw, fh)!;
            expect(z).toBeGreaterThanOrEqual(MIN);
            expect(z).toBeLessThanOrEqual(MAX);
            if (z > MIN) {
              expect(fw * z).toBeLessThanOrEqual(cw + 1e-9);
              expect(fh * z).toBeLessThanOrEqual(ch + 1e-9);
            }
            if (z > MIN && z < MAX) {
              // Tight: one side touches the area.
              expect(
                Math.abs(fw * z - cw) < 1e-6 || Math.abs(fh * z - ch) < 1e-6,
              ).toBe(true);
            }
          }
  });

  it.each([
    [0, 232, 320, 240],
    [957, 0, 320, 240],
    [957, 232, 0, 240],
    [957, 232, 320, 0],
    [-5, 232, 320, 240],
    [NaN, 232, 320, 240],
    [957, Infinity, 320, 240],
    [957, 232, 320, NaN],
  ])(
    "returns null for an unusable size (%s x %s, frame %s x %s)",
    (cw, ch, fw, fh) => {
      expect(fit(cw, ch, fw, fh)).toBeNull();
    },
  );
});
