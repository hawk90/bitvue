/**
 * Listener lifecycle of the small window/document subscribers (#560): the Escape handlers of
 * KeyboardShortcutsDialog / ErrorDialog / ContextMenu and the click-outside + Escape handlers of
 * useDropdown / useControlledDropdown. Each: subscribes on mount (exactly one listener, also under
 * StrictMode's double mount), calls the latest prop after a rerender, removes the same listener on
 * unmount, and does nothing for events fired after unmount.
 */

import { describe, it, expect, vi, afterEach } from "vitest";
import { act, render, renderHook } from "@testing-library/react";
import { KeyboardShortcutsDialog } from "@/components/KeyboardShortcutsDialog";
import { ErrorDialog } from "@/components/ErrorDialog";
import { ContextMenu } from "@/components/ContextMenu";
import type { ContextMenuItemWire } from "@/services/electronBridgeService";
import { useControlledDropdown, useDropdown } from "@/hooks/useDropdown";
import { trackListeners } from "@/test/listenerTracker";

let tracker: ReturnType<typeof trackListeners> | null = null;
function track() {
  tracker = trackListeners();
  return tracker;
}
afterEach(() => {
  tracker?.restore();
  tracker = null;
});

function key(target: Window | Document, k: string) {
  act(() => {
    target.dispatchEvent(
      new KeyboardEvent("keydown", { key: k, bubbles: true }),
    );
  });
}
function mousedownOn(el: EventTarget) {
  act(() => {
    el.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
  });
}

describe("KeyboardShortcutsDialog Escape listener", () => {
  it.each([false, true])(
    "one window keydown listener, Escape closes once (strict=%s)",
    (strict) => {
      const t = track();
      const onClose = vi.fn();
      render(<KeyboardShortcutsDialog isOpen onClose={onClose} />, {
        reactStrictMode: strict,
      });
      expect(t.live("window", "keydown")).toBe(1);
      key(window, "a");
      expect(onClose).not.toHaveBeenCalled();
      key(window, "Escape");
      expect(onClose).toHaveBeenCalledTimes(1);
    },
  );

  it("stays subscribed while closed but ignores Escape", () => {
    const t = track();
    const onClose = vi.fn();
    render(<KeyboardShortcutsDialog isOpen={false} onClose={onClose} />);
    expect(t.live("window", "keydown")).toBe(1);
    key(window, "Escape");
    expect(onClose).not.toHaveBeenCalled();
  });

  it("uses the latest isOpen/onClose after rerender", () => {
    const a = vi.fn();
    const b = vi.fn();
    const { rerender } = render(<KeyboardShortcutsDialog isOpen onClose={a} />);
    rerender(<KeyboardShortcutsDialog isOpen onClose={b} />);
    key(window, "Escape");
    expect(a).not.toHaveBeenCalled();
    expect(b).toHaveBeenCalledTimes(1);
    rerender(<KeyboardShortcutsDialog isOpen={false} onClose={b} />);
    key(window, "Escape");
    expect(b).toHaveBeenCalledTimes(1);
  });

  it("removes the same listener on unmount; Escape afterwards is a no-op", () => {
    const t = track();
    const onClose = vi.fn();
    const { unmount } = render(
      <KeyboardShortcutsDialog isOpen onClose={onClose} />,
    );
    unmount();
    t.expectAllRemoved("window", ["keydown"]);
    key(window, "Escape");
    expect(onClose).not.toHaveBeenCalled();
  });
});

describe("ErrorDialog Escape listener", () => {
  const props = { title: "T", message: "M" };

  it.each([false, true])(
    "one window keydown listener while open (strict=%s)",
    (strict) => {
      const t = track();
      const onClose = vi.fn();
      render(<ErrorDialog isOpen onClose={onClose} {...props} />, {
        reactStrictMode: strict,
      });
      expect(t.live("window", "keydown")).toBe(1);
      key(window, "Enter");
      key(window, "Escape");
      expect(onClose).toHaveBeenCalledTimes(1);
    },
  );

  it("does not subscribe while closed; subscribes on open, unsubscribes on close", () => {
    const t = track();
    const onClose = vi.fn();
    const { rerender } = render(
      <ErrorDialog isOpen={false} onClose={onClose} {...props} />,
    );
    expect(t.added("window", "keydown")).toBe(0);
    rerender(<ErrorDialog isOpen onClose={onClose} {...props} />);
    expect(t.live("window", "keydown")).toBe(1);
    rerender(<ErrorDialog isOpen={false} onClose={onClose} {...props} />);
    t.expectAllRemoved("window", ["keydown"]);
    key(window, "Escape");
    expect(onClose).not.toHaveBeenCalled();
  });

  it("uses the latest onClose after rerender", () => {
    const a = vi.fn();
    const b = vi.fn();
    const { rerender } = render(<ErrorDialog isOpen onClose={a} {...props} />);
    rerender(<ErrorDialog isOpen onClose={b} {...props} />);
    key(window, "Escape");
    expect(a).not.toHaveBeenCalled();
    expect(b).toHaveBeenCalledTimes(1);
  });

  it("removes the same listener on unmount; Escape afterwards is a no-op", () => {
    const t = track();
    const onClose = vi.fn();
    const { unmount } = render(
      <ErrorDialog isOpen onClose={onClose} {...props} />,
    );
    unmount();
    t.expectAllRemoved("window", ["keydown"]);
    key(window, "Escape");
    expect(onClose).not.toHaveBeenCalled();
  });
});

describe("ContextMenu document listeners", () => {
  const items: ContextMenuItemWire[] = [
    {
      id: "a",
      label: "A",
      command: "a",
      guard: "",
      enabled: true,
      disabled_reason: null,
    },
  ];

  it.each([false, true])(
    "one mousedown + one keydown listener on document (strict=%s)",
    (strict) => {
      const t = track();
      const onClose = vi.fn();
      const { getByText } = render(
        <ContextMenu
          x={0}
          y={0}
          items={items}
          onSelect={vi.fn()}
          onClose={onClose}
        />,
        { reactStrictMode: strict },
      );
      expect(t.live("document", "mousedown")).toBe(1);
      expect(t.live("document", "keydown")).toBe(1);
      mousedownOn(getByText("A"));
      expect(onClose).not.toHaveBeenCalled();
      mousedownOn(document.body);
      expect(onClose).toHaveBeenCalledTimes(1);
      key(document, "Escape");
      expect(onClose).toHaveBeenCalledTimes(2);
    },
  );

  it("uses the latest onClose after rerender", () => {
    const a = vi.fn();
    const b = vi.fn();
    const { rerender } = render(
      <ContextMenu x={0} y={0} items={items} onSelect={vi.fn()} onClose={a} />,
    );
    rerender(
      <ContextMenu x={0} y={0} items={items} onSelect={vi.fn()} onClose={b} />,
    );
    key(document, "Escape");
    mousedownOn(document.body);
    expect(a).not.toHaveBeenCalled();
    expect(b).toHaveBeenCalledTimes(2);
  });

  it("removes both listeners on unmount; events afterwards are no-ops", () => {
    const t = track();
    const onClose = vi.fn();
    const { unmount } = render(
      <ContextMenu
        x={0}
        y={0}
        items={items}
        onSelect={vi.fn()}
        onClose={onClose}
      />,
    );
    unmount();
    t.expectAllRemoved("document", ["mousedown", "keydown"]);
    key(document, "Escape");
    mousedownOn(document.body);
    expect(onClose).not.toHaveBeenCalled();
  });

  it("subscribes even with no items (renders nothing)", () => {
    const t = track();
    const onClose = vi.fn();
    render(
      <ContextMenu
        x={0}
        y={0}
        items={[]}
        onSelect={vi.fn()}
        onClose={onClose}
      />,
    );
    expect(t.live("document", "keydown")).toBe(1);
    mousedownOn(document.body);
    // menuRef is null when nothing renders, so an outside click is not detected
    expect(onClose).not.toHaveBeenCalled();
    key(document, "Escape");
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});

/** Attach the hook's refs to real elements so click-outside can be decided. */
function attachRefs(r: {
  dropdownRef: { current: HTMLDivElement | null };
  triggerRef: { current: HTMLElement | null };
}) {
  const dd = document.createElement("div");
  const tr = document.createElement("button");
  document.body.append(dd, tr);
  (r.dropdownRef as { current: HTMLDivElement | null }).current = dd;
  (r.triggerRef as { current: HTMLElement | null }).current = tr;
  return { dd, tr, cleanup: () => (dd.remove(), tr.remove()) };
}

describe("useDropdown document listeners", () => {
  it.each([false, true])(
    "no listeners while closed; one mousedown + one keydown while open (strict=%s)",
    (strict) => {
      const t = track();
      const onClose = vi.fn();
      const { result } = renderHook(() => useDropdown({ onClose }), {
        reactStrictMode: strict,
      });
      expect(t.added("document", "mousedown")).toBe(0);
      expect(t.added("document", "keydown")).toBe(0);
      act(() => result.current.open());
      expect(t.live("document", "mousedown")).toBe(1);
      expect(t.live("document", "keydown")).toBe(1);
      const { dd, tr, cleanup } = attachRefs(result.current);
      mousedownOn(dd);
      mousedownOn(tr);
      expect(result.current.isOpen).toBe(true);
      mousedownOn(document.body);
      expect(result.current.isOpen).toBe(false);
      expect(onClose).toHaveBeenCalledTimes(1);
      t.expectAllRemoved("document", ["mousedown", "keydown"]);
      cleanup();
    },
  );

  it("Escape closes; closeOnEscape/closeOnClickOutside=false skip the listener", () => {
    const t = track();
    const { result } = renderHook(() =>
      useDropdown({ initialOpen: true, closeOnClickOutside: false }),
    );
    expect(t.added("document", "mousedown")).toBe(0);
    key(document, "Escape");
    expect(result.current.isOpen).toBe(false);

    const t2 = renderHook(() =>
      useDropdown({ initialOpen: true, closeOnEscape: false }),
    );
    key(document, "Escape");
    expect(t2.result.current.isOpen).toBe(true);
  });

  it("calls the latest onClose after rerender", () => {
    const a = vi.fn();
    const b = vi.fn();
    const { result, rerender } = renderHook(
      ({ f }) => useDropdown({ initialOpen: true, onClose: f }),
      { initialProps: { f: a } },
    );
    rerender({ f: b });
    expect(result.current.isOpen).toBe(true);
    key(document, "Escape");
    expect(a).not.toHaveBeenCalled();
    expect(b).toHaveBeenCalledTimes(1);
  });

  it("removes listeners on unmount; events afterwards are no-ops", () => {
    const t = track();
    const onClose = vi.fn();
    const { unmount } = renderHook(() =>
      useDropdown({ initialOpen: true, onClose }),
    );
    unmount();
    t.expectAllRemoved("document", ["mousedown", "keydown"]);
    key(document, "Escape");
    mousedownOn(document.body);
    expect(onClose).not.toHaveBeenCalled();
  });
});

describe("useControlledDropdown document listeners", () => {
  it.each([false, true])(
    "listeners follow isOpen; outside mousedown and Escape call onClose (strict=%s)",
    (strict) => {
      const t = track();
      const onClose = vi.fn();
      const { result, rerender } = renderHook(
        ({ open }) => useControlledDropdown(open, onClose),
        { initialProps: { open: false }, reactStrictMode: strict },
      );
      expect(t.added("document", "mousedown")).toBe(0);
      rerender({ open: true });
      expect(t.live("document", "mousedown")).toBe(1);
      expect(t.live("document", "keydown")).toBe(1);
      const { dd, cleanup } = attachRefs(result.current);
      mousedownOn(dd);
      expect(onClose).not.toHaveBeenCalled();
      mousedownOn(document.body);
      key(document, "Escape");
      expect(onClose).toHaveBeenCalledTimes(2);
      rerender({ open: false });
      t.expectAllRemoved("document", ["mousedown", "keydown"]);
      key(document, "Escape");
      expect(onClose).toHaveBeenCalledTimes(2);
      cleanup();
    },
  );

  it("calls the latest onClose; nothing after unmount", () => {
    const t = track();
    const a = vi.fn();
    const b = vi.fn();
    const { rerender, unmount } = renderHook(
      ({ f }) => useControlledDropdown(true, f),
      { initialProps: { f: a } },
    );
    rerender({ f: b });
    key(document, "Escape");
    expect(a).not.toHaveBeenCalled();
    expect(b).toHaveBeenCalledTimes(1);
    unmount();
    t.expectAllRemoved("document", ["mousedown", "keydown"]);
    key(document, "Escape");
    expect(b).toHaveBeenCalledTimes(1);
  });
});
