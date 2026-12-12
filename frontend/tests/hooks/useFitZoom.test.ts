/**
 * useFitZoom (#952 logic, shared with the compare players #969 and the analysis views #962):
 * fits on activation, refits on box resize and frame-size change, ignores unmeasured boxes,
 * follows a replaced box, and stops when inactive.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { act, renderHook } from "@testing-library/react";
import { useFitZoom, type UseFitZoomOptions } from "@/hooks/useFitZoom";
import { ZOOM } from "@/constants/ui";

interface FakeObserver {
  cb: () => void;
  target: Element | null;
  disconnected: boolean;
}

const observers: FakeObserver[] = [];
const savedResizeObserver = globalThis.ResizeObserver;

function box(width: number, height: number): HTMLDivElement {
  const el = document.createElement("div");
  Object.defineProperty(el, "clientWidth", {
    configurable: true,
    value: width,
  });
  Object.defineProperty(el, "clientHeight", {
    configurable: true,
    value: height,
  });
  return el;
}

function resizeTo(el: HTMLDivElement, width: number, height: number) {
  Object.defineProperty(el, "clientWidth", {
    configurable: true,
    value: width,
  });
  Object.defineProperty(el, "clientHeight", {
    configurable: true,
    value: height,
  });
  act(() => {
    for (const o of observers) if (!o.disconnected && o.target === el) o.cb();
  });
}

const live = () => observers.filter((o) => !o.disconnected);

beforeEach(() => {
  observers.length = 0;
  globalThis.ResizeObserver = class {
    private entry: FakeObserver;
    constructor(cb: () => void) {
      this.entry = { cb, target: null, disconnected: false };
      observers.push(this.entry);
    }
    observe(target: Element) {
      this.entry.target = target;
    }
    unobserve() {}
    disconnect() {
      this.entry.disconnected = true;
    }
  } as unknown as typeof ResizeObserver;
});

afterEach(() => {
  globalThis.ResizeObserver = savedResizeObserver;
});

function setup(initial: Partial<UseFitZoomOptions> & { el: HTMLDivElement }) {
  const onFit = vi.fn();
  const ref = { current: initial.el as HTMLDivElement | null };
  const props: UseFitZoomOptions = {
    containerRef: ref,
    frameWidth: 320,
    frameHeight: 240,
    active: true,
    onFit,
    ...initial,
  };
  const hook = renderHook((p: UseFitZoomOptions) => useFitZoom(p), {
    initialProps: props,
  });
  return { onFit, ref, hook, props };
}

describe("useFitZoom", () => {
  it("fits once on activation: min(width ratio, height ratio)", () => {
    // 300x246 player cell at 900x600 with a diff column (#969): width-bound, 300/320.
    const { onFit } = setup({ el: box(300, 246) });
    expect(onFit).toHaveBeenCalledTimes(1);
    expect(onFit).toHaveBeenLastCalledWith(300 / 320);
  });

  it("is height-bound in a short, wide box", () => {
    const { onFit } = setup({ el: box(1000, 120) });
    expect(onFit).toHaveBeenLastCalledWith(0.5);
  });

  it("refits when the box resizes", () => {
    const el = box(320, 240);
    const { onFit } = setup({ el });
    expect(onFit).toHaveBeenLastCalledWith(1);
    resizeTo(el, 640, 480);
    expect(onFit).toHaveBeenLastCalledWith(2);
    expect(onFit).toHaveBeenCalledTimes(2);
  });

  it("refits when the frame size changes", () => {
    const { onFit, hook, props } = setup({ el: box(640, 480) });
    hook.rerender({ ...props, frameWidth: 1280, frameHeight: 960 });
    expect(onFit).toHaveBeenLastCalledWith(0.5);
  });

  it.each([
    ["0x0 (hidden)", 0, 0],
    ["NaN", Number.NaN, 100],
    ["negative", -5, 100],
  ])("leaves the zoom alone for an unmeasured box: %s", (_n, w, h) => {
    const { onFit } = setup({ el: box(w, h) });
    expect(onFit).not.toHaveBeenCalled();
  });

  it("clamps to the zoom range", () => {
    const { onFit: big } = setup({ el: box(100000, 100000) });
    expect(big).toHaveBeenLastCalledWith(ZOOM.MAX);
    const { onFit: small } = setup({ el: box(1, 1) });
    expect(small).toHaveBeenLastCalledWith(ZOOM.MIN);
  });

  it("does nothing while inactive and starts fitting when activated", () => {
    const el = box(640, 480);
    const { onFit, hook, props } = setup({ el, active: false });
    expect(onFit).not.toHaveBeenCalled();
    expect(live()).toHaveLength(0);
    hook.rerender({ ...props, active: true });
    expect(onFit).toHaveBeenLastCalledWith(2);
    expect(live()).toHaveLength(1);
  });

  it("stops observing when deactivated", () => {
    const el = box(640, 480);
    const { onFit, hook, props } = setup({ el });
    hook.rerender({ ...props, active: false });
    expect(live()).toHaveLength(0);
    onFit.mockClear();
    resizeTo(el, 320, 240);
    expect(onFit).not.toHaveBeenCalled();
  });

  it("follows a replaced box when remountKey changes", () => {
    const first = box(640, 480);
    const { onFit, ref, hook, props } = setup({ el: first, remountKey: "a" });
    const second = box(160, 120);
    ref.current = second;
    hook.rerender({ ...props, remountKey: "b" });
    expect(onFit).toHaveBeenLastCalledWith(0.5);
    expect(live().map((o) => o.target)).toEqual([second]);
  });

  it("has no box to measure: no call, no observer", () => {
    const { onFit, ref, hook, props } = setup({ el: box(640, 480) });
    onFit.mockClear();
    ref.current = null;
    hook.rerender({ ...props, remountKey: "gone" });
    expect(onFit).not.toHaveBeenCalled();
    expect(live()).toHaveLength(0);
  });

  it("returns a one-shot fit for a Fit button", () => {
    const el = box(640, 480);
    const { onFit, hook } = setup({ el, active: false });
    act(() => hook.result.current());
    expect(onFit).toHaveBeenCalledWith(2);
    expect(live()).toHaveLength(0);
  });
});
