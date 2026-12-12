/**
 * The frame-type letter drawn on the player canvas (F1 Coding Flow) uses the theme colour of its
 * type. It used to get `var(--frame-p)`, which a canvas ignores, so the letter was drawn in the
 * box's near-black (#707).
 */
import { describe, it, expect, afterEach } from "vitest";
import { drawFrameTypeIndicator } from "@/components/panels/OverlayRenderer/utils/drawing";
import { getFrameTypeColor as canvasFrameTypeColor } from "@/components/panels/OverlayRenderer/utils/colors";
import { FRAME_KIND_FALLBACK_COLORS } from "@/utils/frameType";

function recordingCtx() {
  const texts: { text: string; fillStyle: string }[] = [];
  const ctx = {
    fillStyle: "",
    font: "",
    fillRect: () => {},
    fillText(text: string) {
      texts.push({ text, fillStyle: ctx.fillStyle });
    },
  };
  return { ctx: ctx as unknown as CanvasRenderingContext2D, texts };
}

afterEach(() => {
  document.documentElement.style.removeProperty("--frame-p");
});

describe("drawFrameTypeIndicator", () => {
  it("draws the letter in the theme colour, never a var() string", () => {
    document.documentElement.style.setProperty("--frame-p", "#107c10");
    const { ctx, texts } = recordingCtx();
    drawFrameTypeIndicator(ctx, "P", 320);
    expect(texts).toEqual([{ text: "P", fillStyle: "#107c10" }]);
  });

  it.each([
    ["KEY", FRAME_KIND_FALLBACK_COLORS.i],
    ["B", FRAME_KIND_FALLBACK_COLORS.b],
    ["SW", FRAME_KIND_FALLBACK_COLORS.switch],
    ["?", FRAME_KIND_FALLBACK_COLORS.unknown],
  ])("%s without a stylesheet -> %s", (type, color) => {
    const { ctx, texts } = recordingCtx();
    drawFrameTypeIndicator(ctx, type, 320);
    expect(texts[0].fillStyle).toBe(color);
  });
});

describe("overlay colors.getFrameTypeColor", () => {
  it("uses the shared kind mapping (lowercase and aliases too)", () => {
    expect(canvasFrameTypeColor("i")).toBe(FRAME_KIND_FALLBACK_COLORS.i);
    expect(canvasFrameTypeColor("INTER")).toBe(FRAME_KIND_FALLBACK_COLORS.p);
    expect(canvasFrameTypeColor("B_REF")).toBe(FRAME_KIND_FALLBACK_COLORS.b);
  });
});
