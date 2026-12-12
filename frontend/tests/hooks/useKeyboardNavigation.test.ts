/**
 * useKeyboardNavigation Hook Tests
 *
 * Regression test for a real bug found via screenshot verification (2026-08-20): every
 * modifier-key shortcut in the "File operations"/"Go to frame"/"Selection" groups (Open,
 * Close, Export, Save, Reload, Go to Frame, Undo, Copy, Ctrl+Arrow I-frame jump) registered
 * with `ctrl: true, meta: true` together -- requiring Ctrl AND Cmd/Meta held simultaneously,
 * a chord no user would ever press. A real Electron screenshot confirmed plain ctrl+g left
 * "Go to Frame" completely unreachable (it has no button, only this shortcut) while
 * ctrl+meta+g opened it. Fixed to a single platform-conditional modifier via `isMac()`.
 */

import { describe, it, expect, vi, afterEach } from "vitest";
import { renderHook } from "@testing-library/react";
import { useKeyboardNavigation } from "@/hooks/useKeyboardNavigation";
import * as keyboardShortcuts from "@/utils/keyboardShortcuts";
import { trackListeners } from "@/test/listenerTracker";

function baseCallbacks() {
  return {
    onPreviousFrame: vi.fn(),
    onNextFrame: vi.fn(),
    onFirstFrame: vi.fn(),
    onLastFrame: vi.fn(),
  };
}

function dispatchKeydown(key: string, opts: Partial<KeyboardEventInit> = {}) {
  // Dispatch on document.body (a real Element, has getAttribute) rather than window directly --
  // matches how a real keydown's target is always an in-page element, and how the Electron
  // screenshot harness itself dispatches these (document.activeElement || document.body).
  document.body.dispatchEvent(
    new KeyboardEvent("keydown", { key, bubbles: true, ...opts }),
  );
}

describe("useKeyboardNavigation -- cross-platform modifier for Go to Frame etc.", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("on non-Mac, fires on plain Ctrl+G (not Ctrl+Meta+G)", () => {
    vi.spyOn(keyboardShortcuts, "isMac").mockReturnValue(false);
    const onGoToFrame = vi.fn();
    renderHook(() =>
      useKeyboardNavigation({
        currentIndex: 0,
        totalFrames: 10,
        callbacks: baseCallbacks(),
        onGoToFrame,
      }),
    );

    dispatchKeydown("g", { ctrlKey: true, metaKey: false });
    expect(onGoToFrame).toHaveBeenCalledTimes(1);
  });

  it("on non-Mac, does NOT require Meta held alongside Ctrl", () => {
    vi.spyOn(keyboardShortcuts, "isMac").mockReturnValue(false);
    const onGoToFrame = vi.fn();
    renderHook(() =>
      useKeyboardNavigation({
        currentIndex: 0,
        totalFrames: 10,
        callbacks: baseCallbacks(),
        onGoToFrame,
      }),
    );

    // The bug this regresses: requiring ctrl+meta together means plain ctrl+g (the real,
    // expected shortcut) did nothing.
    dispatchKeydown("g", { ctrlKey: true, metaKey: true });
    expect(onGoToFrame).not.toHaveBeenCalled();
  });

  it("on Mac, fires on plain Cmd+G (not Ctrl+Cmd+G)", () => {
    vi.spyOn(keyboardShortcuts, "isMac").mockReturnValue(true);
    const onGoToFrame = vi.fn();
    renderHook(() =>
      useKeyboardNavigation({
        currentIndex: 0,
        totalFrames: 10,
        callbacks: baseCallbacks(),
        onGoToFrame,
      }),
    );

    dispatchKeydown("g", { ctrlKey: false, metaKey: true });
    expect(onGoToFrame).toHaveBeenCalledTimes(1);
  });

  it("on Mac, does NOT require Ctrl held alongside Cmd", () => {
    vi.spyOn(keyboardShortcuts, "isMac").mockReturnValue(true);
    const onOpenFile = vi.fn();
    renderHook(() =>
      useKeyboardNavigation({
        currentIndex: 0,
        totalFrames: 10,
        callbacks: baseCallbacks(),
        onOpenFile,
      }),
    );

    dispatchKeydown("o", { ctrlKey: true, metaKey: true });
    expect(onOpenFile).not.toHaveBeenCalled();
  });
});

// #560: the single window keydown listener that feeds globalShortcutHandler.
describe("useKeyboardNavigation -- window keydown listener lifecycle", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it.each([false, true])(
    "one listener; a key reaches its callback exactly once (strict=%s)",
    (strict) => {
      const t = trackListeners();
      const cb = baseCallbacks();
      renderHook(
        () =>
          useKeyboardNavigation({
            currentIndex: 3,
            totalFrames: 10,
            callbacks: cb,
          }),
        { reactStrictMode: strict },
      );
      expect(t.live("window", "keydown")).toBe(1);
      dispatchKeydown("ArrowRight");
      dispatchKeydown("Home");
      expect(cb.onNextFrame).toHaveBeenCalledTimes(1);
      expect(cb.onFirstFrame).toHaveBeenCalledTimes(1);
    },
  );

  it("reads the latest index and callbacks without re-subscribing", () => {
    const t = trackListeners();
    const a = baseCallbacks();
    const b = baseCallbacks();
    const { rerender } = renderHook(
      ({ i, cb }) =>
        useKeyboardNavigation({
          currentIndex: i,
          totalFrames: 10,
          callbacks: cb,
        }),
      { initialProps: { i: 3, cb: a } },
    );
    const added = t.added("window", "keydown");
    rerender({ i: 9, cb: b });
    dispatchKeydown("ArrowRight");
    dispatchKeydown("ArrowLeft");
    expect(a.onNextFrame).not.toHaveBeenCalled();
    expect(a.onPreviousFrame).not.toHaveBeenCalled();
    expect(b.onNextFrame).not.toHaveBeenCalled(); // already at the last frame
    expect(b.onPreviousFrame).toHaveBeenCalledTimes(1);
    expect(t.added("window", "keydown")).toBe(added);
  });

  it("removes the listener and its shortcuts on unmount", () => {
    const t = trackListeners();
    const cb = baseCallbacks();
    const { unmount } = renderHook(() =>
      useKeyboardNavigation({
        currentIndex: 3,
        totalFrames: 10,
        callbacks: cb,
      }),
    );
    unmount();
    t.expectAllRemoved("window", ["keydown"]);
    dispatchKeydown("ArrowRight");
    expect(cb.onNextFrame).not.toHaveBeenCalled();
    expect(
      keyboardShortcuts.globalShortcutHandler
        .getAllShortcuts()
        .filter((s) => s.description === "Next frame"),
    ).toEqual([]);
  });
});
