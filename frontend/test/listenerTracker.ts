/**
 * Records every addEventListener/removeEventListener call on `window` and `document` while still
 * forwarding to the real implementation, so a test can assert that a component's subscriptions are
 * balanced: every listener it added is removed again with the same type, the same function and the
 * same capture flag (#560).
 */

import { expect, vi } from "vitest";

type Target = "window" | "document";
interface Call {
  target: Target;
  type: string;
  listener: EventListenerOrEventListenerObject | null;
  capture: boolean;
}

function captureOf(options: unknown): boolean {
  if (typeof options === "boolean") return options;
  return Boolean((options as EventListenerOptions | undefined)?.capture);
}

export function trackListeners() {
  const adds: Call[] = [];
  const removes: Call[] = [];
  const spies = (["window", "document"] as const).flatMap((target) => {
    const obj: EventTarget = target === "window" ? window : document;
    const realAdd = obj.addEventListener.bind(obj);
    const realRemove = obj.removeEventListener.bind(obj);
    return [
      vi.spyOn(obj, "addEventListener").mockImplementation(((
        type: string,
        listener: EventListenerOrEventListenerObject | null,
        options?: boolean | AddEventListenerOptions,
      ) => {
        adds.push({ target, type, listener, capture: captureOf(options) });
        realAdd(type, listener, options);
      }) as typeof obj.addEventListener),
      vi.spyOn(obj, "removeEventListener").mockImplementation(((
        type: string,
        listener: EventListenerOrEventListenerObject | null,
        options?: boolean | EventListenerOptions,
      ) => {
        removes.push({ target, type, listener, capture: captureOf(options) });
        realRemove(type, listener, options);
      }) as typeof obj.removeEventListener),
    ];
  });

  const same = (a: Call, b: Call) =>
    a.target === b.target &&
    a.type === b.type &&
    a.listener === b.listener &&
    a.capture === b.capture;

  /** Listeners of `type` on `target` that were added and not (yet) removed. */
  const live = (target: Target, type: string) => {
    const pending = removes.filter(
      (r) => r.target === target && r.type === type,
    );
    return adds.filter((a) => {
      if (a.target !== target || a.type !== type) return false;
      const i = pending.findIndex((r) => same(a, r));
      if (i < 0) return true;
      pending.splice(i, 1);
      return false;
    }).length;
  };

  const added = (target: Target, type: string) =>
    adds.filter((a) => a.target === target && a.type === type).length;

  return {
    adds,
    removes,
    live,
    added,
    /** Every listener of each type was added at least once and is now removed with the same args. */
    expectAllRemoved(target: Target, types: readonly string[]) {
      for (const type of types) {
        expect(added(target, type), `${target} ${type} added`).toBeGreaterThan(
          0,
        );
        expect(live(target, type), `${target} ${type} still live`).toBe(0);
      }
    },
    restore() {
      for (const s of spies) s.mockRestore();
    },
  };
}
