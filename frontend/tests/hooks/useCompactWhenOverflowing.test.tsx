/**
 * The Syntax Detail tab row goes compact (icons, active tab keeps its label) while the full row
 * does not fit (#709). jsdom has no layout, so widths are driven by hand: `fullW` is what the row
 * needs in full form, `boxW` the room it has, and the fake ResizeObserver fires on demand.
 */
import { describe, it, expect, beforeEach, afterEach, vi } from "vitest";
import { act, render } from "@testing-library/react";
import { useCompactWhenOverflowing } from "@/hooks/useCompactWhenOverflowing";

let boxW = 0;
let fullW = 0;
const COMPACT_W = 120; // what the row needs in compact form
let compactNow = false;
const observers: (() => void)[] = [];

class FakeResizeObserver {
  constructor(private cb: () => void) {}
  observe() {
    observers.push(this.cb);
  }
  unobserve() {}
  disconnect() {
    const i = observers.indexOf(this.cb);
    if (i >= 0) observers.splice(i, 1);
  }
}

function Row({ items }: { items: readonly string[] }) {
  const { ref, compact } = useCompactWhenOverflowing<HTMLDivElement>(items);
  compactNow = compact;
  return (
    <div ref={ref} data-compact={compact}>
      {items.join(",")}
    </div>
  );
}

function resize(width: number) {
  boxW = width;
  act(() => observers.slice().forEach((cb) => cb()));
}

const savedRO = globalThis.ResizeObserver;
beforeEach(() => {
  observers.length = 0;
  compactNow = false;
  globalThis.ResizeObserver =
    FakeResizeObserver as unknown as typeof ResizeObserver;
  vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockImplementation(
    () => boxW,
  );
  vi.spyOn(HTMLElement.prototype, "scrollWidth", "get").mockImplementation(() =>
    Math.max(boxW, compactNow ? COMPACT_W : fullW),
  );
});
afterEach(() => {
  globalThis.ResizeObserver = savedRO;
  vi.restoreAllMocks();
});

const AV1_TABS = ["Frame", "Refs", "Stats", "Search"] as const;

describe("useCompactWhenOverflowing", () => {
  it("stays in full form when the row fits (1280 window: 302px box, ~295px row)", () => {
    boxW = 302;
    fullW = 295;
    render(<Row items={AV1_TABS} />);
    expect(compactNow).toBe(false);
  });

  it("an exact fit is not an overflow", () => {
    boxW = 300;
    fullW = 300;
    render(<Row items={AV1_TABS} />);
    expect(compactNow).toBe(false);
  });

  it("goes compact on mount when the row does not fit (900 window: 207px box)", () => {
    boxW = 207;
    fullW = 295;
    render(<Row items={AV1_TABS} />);
    expect(compactNow).toBe(true);
  });

  it("follows the sidebar: narrow -> compact, wide enough again -> full", () => {
    boxW = 400;
    fullW = 295;
    render(<Row items={AV1_TABS} />);
    expect(compactNow).toBe(false);
    resize(250);
    expect(compactNow).toBe(true);
    resize(294); // still 1px short of the remembered full width
    expect(compactNow).toBe(true);
    resize(295);
    expect(compactNow).toBe(false);
  });

  it("does not flip back while compact even though the compact row fits easily", () => {
    boxW = 200;
    fullW = 295;
    render(<Row items={AV1_TABS} />);
    for (let i = 0; i < 5; i++) {
      resize(200);
      expect(compactNow).toBe(true);
    }
  });

  it("a new item set (another codec's tabs) is measured again from full form", () => {
    boxW = 330;
    fullW = 340;
    const { rerender } = render(<Row items={[...AV1_TABS, "QM"]} />);
    expect(compactNow).toBe(true);
    fullW = 295; // fewer tabs now fit
    act(() => rerender(<Row items={AV1_TABS} />));
    expect(compactNow).toBe(false);
  });

  it("disconnects its observer on unmount", () => {
    boxW = 300;
    fullW = 100;
    const { unmount } = render(<Row items={AV1_TABS} />);
    expect(observers).toHaveLength(1);
    unmount();
    expect(observers).toHaveLength(0);
  });
});
