/**
 * utils/interactiveTooltips/TooltipManager.ts: show/hide/dismiss rules (unknown id, dismissed,
 * showOnce, the 3-times cap), auto-hide delay boundaries, text inserted as text (no HTML),
 * click-outside, positioning, and localStorage state (debounced save, corrupt state ignored).
 */
import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { TooltipManager } from "@/utils/interactiveTooltips/TooltipManager";
import type { TooltipConfig } from "@/utils/interactiveTooltips/types";
import { TIMING, DIMENSIONS } from "@/constants/ui";

const KEY = "bitvue-tooltips";

function config(over: Partial<TooltipConfig> = {}): TooltipConfig {
  return {
    id: "tip",
    title: "Title",
    description: "Description",
    position: "bottom",
    ...over,
  };
}

function target(rect: Partial<DOMRect> = {}): HTMLElement {
  const el = document.createElement("button");
  document.body.appendChild(el);
  const r = {
    top: 100,
    bottom: 120,
    left: 100,
    right: 140,
    width: 40,
    height: 20,
    x: 100,
    y: 100,
    ...rect,
  };
  el.getBoundingClientRect = () => ({ ...r, toJSON: () => r }) as DOMRect;
  return el;
}

const shown = () => document.querySelectorAll(".interactive-tooltip");

beforeEach(() => {
  vi.useFakeTimers();
  localStorage.clear();
  document.body.innerHTML = "";
});

afterEach(() => {
  vi.useRealTimers();
});

describe("show / hide", () => {
  it("an unregistered id shows nothing", () => {
    const m = new TooltipManager();
    expect(m.show("nope", target())).toBe(false);
    expect(shown()).toHaveLength(0);
  });

  it("shows one tooltip; a second show replaces the first", () => {
    const m = new TooltipManager();
    m.register(config({ id: "a" }));
    m.register(config({ id: "b" }));
    expect(m.show("a", target())).toBe(true);
    expect(m.show("b", target())).toBe(true);
    expect(shown()).toHaveLength(1);
    expect(shown()[0].getAttribute("data-tooltip-id")).toBe("b");
  });

  it("unregister makes the id unknown again", () => {
    const m = new TooltipManager();
    m.register(config());
    m.unregister("tip");
    expect(m.show("tip", target())).toBe(false);
  });

  it("hide with nothing shown is a no-op", () => {
    const m = new TooltipManager();
    expect(() => m.hide()).not.toThrow();
  });

  it("auto-hides after the default delay, not one ms earlier", () => {
    const m = new TooltipManager();
    m.register(config());
    m.show("tip", target());
    vi.advanceTimersByTime(TIMING.TOOLTIP_AUTO_HIDE_DELAY - 1);
    expect(shown()).toHaveLength(1);
    vi.advanceTimersByTime(1);
    expect(shown()).toHaveLength(0);
  });

  it("delay: 0 hides on the next tick; delay: false never auto-hides", () => {
    const m = new TooltipManager();
    m.register(config({ id: "zero", delay: 0 }));
    m.register(config({ id: "never", delay: false as unknown as number }));
    m.show("zero", target());
    vi.advanceTimersByTime(0);
    expect(shown()).toHaveLength(0);
    m.show("never", target());
    vi.advanceTimersByTime(TIMING.TOOLTIP_AUTO_HIDE_DELAY * 10);
    expect(shown()).toHaveLength(1);
  });
});

describe("when a tooltip is shown", () => {
  it("at most 3 times per id", () => {
    const m = new TooltipManager();
    m.register(config());
    const results = [1, 2, 3, 4].map(() => m.show("tip", target()));
    expect(results).toEqual([true, true, true, false]);
    expect(m.getStats().shownTotal).toBe(3);
  });

  it("showOnce: once, then never", () => {
    const m = new TooltipManager();
    m.register(config({ showOnce: true }));
    expect(m.show("tip", target())).toBe(true);
    expect(m.show("tip", target())).toBe(false);
  });

  it("showOnce with hasSeenBefore never shows; without showOnce it still shows", () => {
    const m = new TooltipManager();
    m.register(config({ id: "once", showOnce: true }));
    m.register(config({ id: "many" }));
    expect(m.show("once", target(), { hasSeenBefore: true })).toBe(false);
    expect(m.show("many", target(), { hasSeenBefore: true })).toBe(true);
  });

  it("never after dismiss", () => {
    const m = new TooltipManager();
    m.register(config());
    m.dismiss("tip");
    expect(m.show("tip", target())).toBe(false);
    expect(m.getStats()).toEqual({
      registered: 1,
      dismissed: 1,
      shownTotal: 0,
    });
  });
});

describe("content", () => {
  it("title, description and shortcut are text, not HTML", () => {
    const m = new TooltipManager();
    m.register(
      config({
        title: "<img src=x onerror=alert(1)>",
        description: "<b>bold</b>",
        shortcut: "<kbd>Ctrl</kbd>",
      }),
    );
    m.show("tip", target());
    const t = shown()[0];
    expect(t.querySelector("img")).toBeNull();
    expect(t.querySelector("b")).toBeNull();
    expect(t.querySelector(".tooltip-title")?.textContent).toBe(
      "<img src=x onerror=alert(1)>",
    );
    expect(t.querySelectorAll("kbd")).toHaveLength(1);
    expect(t.querySelector("kbd")?.textContent).toBe("<kbd>Ctrl</kbd>");
  });

  it("no close button when dismissible is false; no shortcut row without a shortcut", () => {
    const m = new TooltipManager();
    m.register(config({ dismissible: false }));
    m.show("tip", target());
    expect(shown()[0].querySelector(".tooltip-close")).toBeNull();
    expect(shown()[0].querySelector(".tooltip-shortcut")).toBeNull();
  });

  it("the close button dismisses and hides", () => {
    const m = new TooltipManager();
    m.register(config());
    m.show("tip", target());
    (shown()[0].querySelector(".tooltip-close") as HTMLElement).click();
    expect(shown()).toHaveLength(0);
    expect(m.getStats().dismissed).toBe(1);
  });

  it("the action button needs both a label and a handler; clicking runs it and hides", () => {
    const m = new TooltipManager();
    const onAction = vi.fn();
    m.register(config({ id: "label-only", actionLabel: "Go" }));
    m.register(config({ id: "both", actionLabel: "Go", onAction }));
    m.show("label-only", target());
    expect(shown()[0].querySelector(".tooltip-action")).toBeNull();
    m.show("both", target());
    (shown()[0].querySelector(".tooltip-action") as HTMLElement).click();
    expect(onAction).toHaveBeenCalledTimes(1);
    expect(shown()).toHaveLength(0);
  });
});

describe("click outside", () => {
  it("a click outside hides it; clicks on the tooltip or the target do not", () => {
    const m = new TooltipManager();
    m.register(config({ delay: false as unknown as number }));
    const t = target();
    m.show("tip", t);
    vi.advanceTimersByTime(0); // listener is attached on the next tick
    (shown()[0].querySelector(".tooltip-description") as HTMLElement).click();
    t.click();
    expect(shown()).toHaveLength(1);
    const outside = document.createElement("div");
    document.body.appendChild(outside);
    outside.click();
    expect(shown()).toHaveLength(0);
  });
});

describe("positioning", () => {
  beforeEach(() => {
    vi.stubGlobal("innerWidth", 1000);
    vi.stubGlobal("innerHeight", 1000);
  });
  afterEach(() => vi.unstubAllGlobals());

  const OFF = DIMENSIONS.TOOLTIP_OFFSET;

  it.each([
    ["bottom", { top: `${120 + OFF}px` }],
    ["top", { bottom: `${1000 - 100 + OFF}px` }],
    ["right", { left: `${140 + OFF}px` }],
    ["left", { right: `${1000 - 100 + OFF}px` }],
  ] as const)("%s", (position, style) => {
    const m = new TooltipManager();
    m.register(config({ position }));
    m.show("tip", target());
    const el = shown()[0] as HTMLElement;
    expect(el.style.position).toBe("absolute");
    for (const [k, v] of Object.entries(style)) {
      expect(el.style[k as "top"]).toBe(v);
    }
  });

  it.each([
    ["near the top -> below", { top: 100, bottom: 120 }, "top"],
    ["near the bottom -> above", { top: 900, bottom: 920 }, "bottom"],
    [
      "middle, near the left -> right",
      { top: 500, bottom: 520, left: 10, right: 50 },
      "left",
    ],
    [
      "middle, near the right -> left",
      { top: 500, bottom: 520, left: 900, right: 940 },
      "right",
    ],
    [
      "dead centre -> above",
      { top: 500, bottom: 520, left: 500, right: 540 },
      "bottom",
    ],
  ] as const)("auto: %s", (_n, rect, setProp) => {
    const m = new TooltipManager();
    m.register(config({ position: "auto" }));
    m.show("tip", target(rect));
    const el = shown()[0] as HTMLElement;
    expect(el.style[setProp]).not.toBe("");
  });
});

describe("saved state", () => {
  it("saves once after the debounce delay, with the dismissed ids and show counts", () => {
    const m = new TooltipManager();
    m.register(config({ id: "a" }));
    m.show("a", target());
    m.dismiss("b");
    vi.advanceTimersByTime(TIMING.STORAGE_DEBOUNCE_DELAY - 1);
    expect(localStorage.getItem(KEY)).toBeNull();
    vi.advanceTimersByTime(1);
    expect(JSON.parse(localStorage.getItem(KEY)!)).toEqual({
      dismissed: ["b"],
      shown: { a: 1 },
    });
  });

  it("a new manager reads it back", () => {
    localStorage.setItem(
      KEY,
      JSON.stringify({ dismissed: ["x"], shown: { y: 3 } }),
    );
    const m = new TooltipManager();
    m.register(config({ id: "x" }));
    m.register(config({ id: "y" }));
    expect(m.show("x", target())).toBe(false);
    expect(m.show("y", target())).toBe(false); // already shown 3 times
    expect(m.getStats()).toEqual({
      registered: 2,
      dismissed: 1,
      shownTotal: 3,
    });
  });

  it.each([
    ["corrupt JSON", "{not json"],
    ["empty object", "{}"],
    ["null", "null"],
  ])("%s is ignored", (_n, raw) => {
    localStorage.setItem(KEY, raw);
    const m = new TooltipManager();
    m.register(config());
    expect(m.show("tip", target())).toBe(true);
  });

  it("reset clears state, storage and a pending save", () => {
    const m = new TooltipManager();
    m.register(config());
    m.show("tip", target());
    m.reset();
    vi.advanceTimersByTime(TIMING.STORAGE_DEBOUNCE_DELAY * 2);
    expect(localStorage.getItem(KEY)).toBeNull();
    expect(m.getStats()).toEqual({
      registered: 1,
      dismissed: 0,
      shownTotal: 0,
    });
  });

  it("a failing localStorage write is swallowed", () => {
    const m = new TooltipManager();
    m.register(config());
    const spy = vi
      .spyOn(Storage.prototype, "setItem")
      .mockImplementation(() => {
        throw new Error("QuotaExceededError");
      });
    m.show("tip", target());
    expect(() =>
      vi.advanceTimersByTime(TIMING.STORAGE_DEBOUNCE_DELAY),
    ).not.toThrow();
    spy.mockRestore();
  });
});
