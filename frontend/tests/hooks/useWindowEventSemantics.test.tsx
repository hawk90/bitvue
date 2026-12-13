/**
 * useWindowEvent / useDocumentEvent semantics the call sites rely on (#560): latest handler
 * without re-subscribing, `enabled`, option values (not object identity) as the re-subscribe key,
 * capture listeners removed with capture, typed CustomEvent detail, StrictMode, document target.
 */

import { describe, it, expect, vi, afterEach } from "vitest";
import { act, renderHook } from "@testing-library/react";
import { useDocumentEvent, useWindowEvent } from "@/hooks/useWindowEvent";
import { trackListeners } from "@/test/listenerTracker";

let t: ReturnType<typeof trackListeners>;
afterEach(() => t?.restore());

function fire(target: EventTarget, type: string, detail?: unknown) {
  act(() => {
    target.dispatchEvent(new CustomEvent(type, { detail }));
  });
}

describe("useWindowEvent", () => {
  it.each([false, true])(
    "one listener on the named event; handler runs once per event (strict=%s)",
    (strict) => {
      t = trackListeners();
      const h = vi.fn();
      renderHook(() => useWindowEvent("x-one", h), { reactStrictMode: strict });
      expect(t.live("window", "x-one")).toBe(1);
      fire(window, "x-other");
      expect(h).not.toHaveBeenCalled();
      fire(window, "x-one");
      expect(h).toHaveBeenCalledTimes(1);
    },
  );

  it("passes the CustomEvent with its detail", () => {
    const seen: string[] = [];
    renderHook(() =>
      useWindowEvent<string>("x-detail", (e) => seen.push(e.detail)),
    );
    fire(window, "x-detail", "abc");
    expect(seen).toEqual(["abc"]);
  });

  it("calls the latest handler and does not re-subscribe when only the handler changes", () => {
    t = trackListeners();
    const a = vi.fn();
    const b = vi.fn();
    const { rerender } = renderHook(({ h }) => useWindowEvent("x-latest", h), {
      initialProps: { h: a },
    });
    rerender({ h: b });
    fire(window, "x-latest");
    expect(a).not.toHaveBeenCalled();
    expect(b).toHaveBeenCalledTimes(1);
    expect(t.added("window", "x-latest")).toBe(1);
  });

  it("an options object literal each render does not re-subscribe", () => {
    t = trackListeners();
    const { rerender } = renderHook(() =>
      useWindowEvent("x-opts", vi.fn(), { passive: true }),
    );
    rerender();
    rerender();
    expect(t.added("window", "x-opts")).toBe(1);
  });

  it.each([
    [{ passive: true }, { passive: false }],
    [{ once: false }, { once: true }],
    [{ capture: false }, { capture: true }],
  ])("re-subscribes when an option value changes (%o -> %o)", (o1, o2) => {
    t = trackListeners();
    const { rerender } = renderHook(
      ({ o }) => useWindowEvent("x-optchange", vi.fn(), o),
      { initialProps: { o: o1 as AddEventListenerOptions } },
    );
    rerender({ o: o2 });
    expect(t.added("window", "x-optchange")).toBe(2);
    expect(t.live("window", "x-optchange")).toBe(1);
  });

  it("re-subscribes when the signal changes", () => {
    t = trackListeners();
    const s1 = new AbortController().signal;
    const s2 = new AbortController().signal;
    const { rerender } = renderHook(
      ({ s }) => useWindowEvent("x-signal", vi.fn(), { signal: s }),
      { initialProps: { s: s1 } },
    );
    rerender({ s: s2 });
    expect(t.added("window", "x-signal")).toBe(2);
  });

  it("re-subscribes to the new name when the event name changes", () => {
    t = trackListeners();
    const h = vi.fn();
    const { rerender } = renderHook(({ n }) => useWindowEvent(n, h), {
      initialProps: { n: "x-old" },
    });
    rerender({ n: "x-new" });
    expect(t.live("window", "x-old")).toBe(0);
    fire(window, "x-old");
    expect(h).not.toHaveBeenCalled();
    fire(window, "x-new");
    expect(h).toHaveBeenCalledTimes(1);
  });

  it("removes a capture listener with capture (otherwise it would stay attached)", () => {
    t = trackListeners();
    const h = vi.fn();
    const { unmount } = renderHook(() =>
      useWindowEvent("x-capture", h, { capture: true }),
    );
    expect(t.adds.find((c) => c.type === "x-capture")?.capture).toBe(true);
    unmount();
    t.expectAllRemoved("window", ["x-capture"]);
    fire(window, "x-capture");
    expect(h).not.toHaveBeenCalled();
  });

  it("does not forward `enabled` to addEventListener", () => {
    const spy = vi.spyOn(window, "addEventListener");
    renderHook(() =>
      useWindowEvent("x-fwd", vi.fn(), { enabled: true, passive: true }),
    );
    renderHook(() => useWindowEvent("x-fwd2", vi.fn(), { enabled: true }));
    expect(spy.mock.calls.find((c) => c[0] === "x-fwd")?.[2]).toEqual({
      passive: true,
    });
    expect(spy.mock.calls.find((c) => c[0] === "x-fwd2")?.[2]).toBeUndefined();
    spy.mockRestore();
  });

  it("enabled=false attaches nothing; toggling subscribes and unsubscribes", () => {
    t = trackListeners();
    const h = vi.fn();
    const { rerender, unmount } = renderHook(
      ({ on }) => useWindowEvent("x-enabled", h, { enabled: on }),
      { initialProps: { on: false } },
    );
    expect(t.added("window", "x-enabled")).toBe(0);
    fire(window, "x-enabled");
    expect(h).not.toHaveBeenCalled();
    rerender({ on: true });
    fire(window, "x-enabled");
    expect(h).toHaveBeenCalledTimes(1);
    rerender({ on: false });
    t.expectAllRemoved("window", ["x-enabled"]);
    fire(window, "x-enabled");
    expect(h).toHaveBeenCalledTimes(1);
    unmount();
    expect(t.removes.filter((c) => c.type === "x-enabled").length).toBe(1);
  });

  it("removes the same listener on unmount; events afterwards are no-ops", () => {
    t = trackListeners();
    const h = vi.fn();
    const { unmount } = renderHook(() => useWindowEvent("x-unmount", h));
    unmount();
    t.expectAllRemoved("window", ["x-unmount"]);
    fire(window, "x-unmount");
    expect(h).not.toHaveBeenCalled();
  });
});

describe("useDocumentEvent", () => {
  it.each([false, true])(
    "listens on document, not window (strict=%s)",
    (strict) => {
      t = trackListeners();
      const h = vi.fn();
      const { unmount } = renderHook(() => useDocumentEvent("x-doc", h), {
        reactStrictMode: strict,
      });
      expect(t.live("document", "x-doc")).toBe(1);
      expect(t.added("window", "x-doc")).toBe(0);
      fire(window, "x-doc");
      expect(h).not.toHaveBeenCalled();
      fire(document, "x-doc");
      expect(h).toHaveBeenCalledTimes(1);
      unmount();
      t.expectAllRemoved("document", ["x-doc"]);
      fire(document, "x-doc");
      expect(h).toHaveBeenCalledTimes(1);
    },
  );

  it("reads the latest handler and honours enabled", () => {
    const a = vi.fn();
    const b = vi.fn();
    const { rerender } = renderHook(
      ({ h, on }) => useDocumentEvent("x-doc2", h, { enabled: on }),
      { initialProps: { h: a, on: true } },
    );
    rerender({ h: b, on: true });
    fire(document, "x-doc2");
    rerender({ h: b, on: false });
    fire(document, "x-doc2");
    expect(a).not.toHaveBeenCalled();
    expect(b).toHaveBeenCalledTimes(1);
  });
});
