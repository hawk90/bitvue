/**
 * Mode stats badge vs legend (#961): on a 136x72 picture (F2 Predictions) the top-left
 * "Blocks / Modes" badge covered the shrunken legend. The badge now keeps clear of the legend
 * box -- full size when there is room, shrunk into the free strip otherwise, omitted when even
 * the minimum size does not fit. Also: ReferenceOverlay's info box is black in both themes, so
 * its secondary lines use the tooltip text token, not --text-secondary (dark in the light theme).
 */
import { describe, it, expect, afterEach } from "vitest";
import {
  drawModeStatsBadge,
  drawLegend,
  layoutModeStatsBadge,
  layoutLegend,
} from "@/components/panels/OverlayRenderer/utils/drawing";
import { PredictionOverlay } from "@/components/panels/OverlayRenderer/renderers/PredictionRenderer";
import { ReferenceOverlay } from "@/components/panels/OverlayRenderer/renderers/ReferenceRenderer";
import type { FrameInfo } from "@/types/video";

type Rect = { x: number; y: number; width: number; height: number };

const overlaps = (a: Rect, b: Rect) =>
  a.x < b.x + b.width &&
  b.x < a.x + a.width &&
  a.y < b.y + b.height &&
  b.y < a.y + a.height;

const measure = (t: string) => t.length * 6;
const PRED_LABELS = ["NEWMV", "NEARESTMV", "NEARMV", "Compound"].map((l) => ({
  label: l,
  color: "#123456",
}));

function fakeCtx() {
  const rects: (Rect & { fill: string })[] = [];
  const texts: {
    text: string;
    x: number;
    y: number;
    fill: string;
    alpha: number;
    font: string;
  }[] = [];
  const ctx = {
    fillStyle: "",
    strokeStyle: "",
    lineWidth: 1,
    globalAlpha: 1,
    font: "",
    textAlign: "",
    textBaseline: "",
    measureText: (t: string) => ({ width: measure(t) }),
    fillRect(x: number, y: number, width: number, height: number) {
      rects.push({ x, y, width, height, fill: ctx.fillStyle });
    },
    strokeRect() {},
    fillText(text: string, x: number, y: number) {
      texts.push({
        text,
        x,
        y,
        fill: ctx.fillStyle,
        alpha: ctx.globalAlpha,
        font: ctx.font,
      });
    },
    beginPath() {},
    arc() {},
    fill() {},
    stroke() {},
    moveTo() {},
    lineTo() {},
    closePath() {},
  };
  return {
    ctx: ctx as unknown as CanvasRenderingContext2D,
    raw: ctx,
    rects,
    texts,
  };
}

describe("layoutModeStatsBadge", () => {
  it("no legend: full size at (10, 10)", () => {
    expect(layoutModeStatsBadge(160, 50, null, 320)).toEqual({
      x: 10,
      y: 10,
      width: 160,
      height: 50,
      scale: 1,
    });
  });

  it("a legend clear of the badge keeps it at full size (normal-size picture)", () => {
    const legend = layoutLegend(measure, PRED_LABELS, 1280, 720).box;
    const b = layoutModeStatsBadge(160, 50, legend, 1280)!;
    expect(b.scale).toBe(1);
    expect(overlaps(b, legend)).toBe(false);
  });

  it.each([
    [136, 72],
    [128, 72],
    [194, 72],
    [320, 180],
    [72, 40],
    [256, 144],
  ])("%sx%s: the badge never overlaps the legend", (w, h) => {
    const legend = layoutLegend(measure, PRED_LABELS, w, h).box;
    const b = layoutModeStatsBadge(160, 50, legend, w);
    if (b) {
      expect(overlaps(b, legend)).toBe(false);
      expect(b.x + b.width).toBeLessThanOrEqual(w);
      expect(b.scale).toBeGreaterThanOrEqual(0.5);
      expect(b.scale).toBeLessThanOrEqual(1);
    }
  });

  it("uses the strip above the legend when that is the larger free area", () => {
    const legend = { x: 0, y: 40, width: 300, height: 20 };
    const b = layoutModeStatsBadge(160, 50, legend, 300)!;
    expect(b.y + b.height).toBeLessThanOrEqual(legend.y);
    expect(b.scale).toBeCloseTo(38 / 60, 10);
  });

  it("uses the strip left of the legend when that is the larger free area", () => {
    const legend = { x: 120, y: 0, width: 80, height: 100 };
    const b = layoutModeStatsBadge(160, 50, legend, 200)!;
    expect(b.x + b.width).toBeLessThanOrEqual(legend.x);
    expect(b.scale).toBeCloseTo(118 / 170, 10);
  });

  it("omits the badge when the legend leaves no room for a readable one", () => {
    expect(
      layoutModeStatsBadge(
        160,
        50,
        { x: 5, y: 5, width: 100, height: 60 },
        110,
      ),
    ).toBeNull();
  });

  // The legend is anchored bottom-right (layoutLegend): a smaller legend has a lower top edge.
  it("metamorphic: a shorter bottom-anchored legend never shrinks the badge", () => {
    let prev = 0;
    for (let y = 0; y <= 96; y += 4) {
      const b = layoutModeStatsBadge(
        160,
        50,
        { x: 0, y, width: 300, height: 100 - y },
        300,
      );
      const s = b?.scale ?? 0;
      expect(s).toBeGreaterThanOrEqual(prev);
      prev = s;
    }
  });
});

describe("drawModeStatsBadge", () => {
  it("full size draws the original 160x50 box and lines at (20, 28) / (20, 48)", () => {
    const { ctx, rects, texts } = fakeCtx();
    drawModeStatsBadge(ctx, ["Blocks: 4", "Modes: 2"], null, 320);
    expect(rects).toEqual([
      { x: 10, y: 10, width: 160, height: 50, fill: "rgba(0, 0, 0, 0.7)" },
    ]);
    expect(texts.map((t) => [t.text, t.x, t.y, t.font])).toEqual([
      ["Blocks: 4", 20, 28, "12px monospace"],
      ["Modes: 2", 20, 48, "12px monospace"],
    ]);
  });

  it("a shrunk badge scales its font and text offsets with the box", () => {
    const { ctx, rects, texts } = fakeCtx();
    drawModeStatsBadge(
      ctx,
      ["Blocks: 4", "Modes: 2"],
      { x: 0, y: 40, width: 300, height: 20 },
      300,
    );
    const s = rects[0].width / 160;
    expect(s).toBeLessThan(1);
    expect(texts[0].font).toBe(`${12 * s}px monospace`);
    expect(texts[1].y).toBeCloseTo(rects[0].y + 38 * s, 10);
  });
});

describe("PredictionOverlay on a 136x72 picture (#961)", () => {
  function frame(w: number, h: number): FrameInfo {
    const gw = w / 8;
    const gh = h / 8;
    const modes = Array.from(
      { length: gw * gh },
      (_, i) => [13, 14, 15, 16][i % 4],
    );
    return {
      frame_index: 2,
      frame_type: "P",
      size: 96,
      prediction_mode_grid: {
        modes,
        block_w: 8,
        block_h: 8,
        grid_w: gw,
        grid_h: gh,
      },
    } as unknown as FrameInfo;
  }

  it.each([
    [136, 72],
    [1280, 720],
  ])("%sx%s: the stats badge and the legend box do not overlap", (w, h) => {
    const { ctx, rects } = fakeCtx();
    PredictionOverlay({
      ctx,
      width: w,
      height: h,
      frame: frame(w, h),
    } as never);
    const dark = rects.filter((r) => r.fill === "rgba(0, 0, 0, 0.7)");
    // legend box, then badge box (unless omitted)
    expect(dark.length).toBeGreaterThanOrEqual(1);
    const [legend, badge] = dark;
    if (badge) expect(overlaps(badge, legend)).toBe(false);
    if (w === 1280) expect(badge).toMatchObject({ x: 10, y: 10, width: 160 });
    // 136x72: the legend fills the picture, so the unreadably small badge is left out.
    if (w === 136) expect(badge).toBeUndefined();
  });

  it("drawLegend returns the box it drew", () => {
    const { ctx, rects } = fakeCtx();
    const l = drawLegend(ctx, PRED_LABELS, 136, 72)!;
    expect(l.box).toEqual({
      x: rects[0].x,
      y: rects[0].y,
      width: rects[0].width,
      height: rects[0].height,
    });
    expect(drawLegend(ctx, [], 136, 72)).toBeNull();
  });
});

describe("ReferenceOverlay info box text (#961)", () => {
  afterEach(() => {
    const root = document.documentElement.style;
    root.removeProperty("--text-secondary");
    root.removeProperty("--text-tooltip");
  });

  it.each([
    [
      "key frame",
      { frame_type: "I", ref_frames: [] },
      "Key frame - no references",
    ],
    ["inter frame", { frame_type: "P", ref_frames: [0, 1] }, "[0, 1]"],
  ])(
    "%s: the secondary line uses the tooltip token in the light theme, then alpha resets",
    (_n, extra, line) => {
      const root = document.documentElement.style;
      root.setProperty("--text-secondary", "rgb(0 0 0 / 65%)");
      root.setProperty("--text-tooltip", "rgb(255 255 255 / 90%)");
      const { ctx, raw, texts } = fakeCtx();
      ReferenceOverlay({
        ctx,
        width: 640,
        height: 360,
        frame: { frame_index: 3, ...extra } as unknown as FrameInfo,
      } as never);
      const t = texts.find((x) => x.text === line)!;
      expect(t.fill).toBe("rgb(255 255 255 / 90%)");
      expect(t.alpha).toBe(0.7);
      for (const x of texts.filter((x) =>
        /^(Current|Frame Type|References)/.test(x.text),
      ))
        expect(x.fill).toBe("rgb(255 255 255 / 90%)");
      expect(raw.globalAlpha).toBe(1);
    },
  );
});
