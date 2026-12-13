/**
 * useWindowEvent / useDocumentEvent
 *
 * The one place a component subscribes to a `window` or `document` event (#560). Every
 * hand-rolled `addEventListener` in an effect needs a matching `removeEventListener` with the same
 * function and the same `capture` flag; getting either wrong leaks a listener. These hooks own
 * that pairing.
 *
 * - The handler is read through a ref, so passing a new closure every render neither
 *   re-subscribes nor calls a stale one.
 * - Re-subscription happens only when the event name, `enabled`, or an option value
 *   (`capture`/`passive`/`once`/`signal`) changes -- an options object literal is fine.
 * - `enabled: false` keeps no listener at all (for "only while open/dragging" subscriptions).
 * - A name not in `WindowEventMap`/`DocumentEventMap` (e.g. the `menu-*` CustomEvents) types the
 *   event as `CustomEvent<D>`.
 *
 * ```tsx
 * useWindowEvent("keydown", (e) => { if (e.key === "Escape") onClose(); }, { enabled: isOpen });
 * useWindowEvent<string>("menu-open-recent-file", (e) => open(e.detail));
 * useDocumentEvent("mousedown", onOutside, { enabled: isOpen });
 * ```
 */

import { useEffect, useRef } from "react";

export interface UseEventOptions extends AddEventListenerOptions {
  /** When false no listener is attached. Default true. */
  enabled?: boolean;
}

function useEventListener(
  targetKind: "window" | "document",
  type: string,
  handler: (event: Event) => void,
  options: UseEventOptions | undefined,
): void {
  const handlerRef = useRef(handler);
  handlerRef.current = handler;
  const optionsRef = useRef(options);
  optionsRef.current = options;

  const enabled = options?.enabled ?? true;
  const capture = options?.capture;
  const passive = options?.passive;
  const once = options?.once;
  const signal = options?.signal;

  useEffect(() => {
    if (!enabled) return;
    const target: EventTarget = targetKind === "window" ? window : document;
    const listener = (event: Event) => {
      handlerRef.current(event);
    };
    let listenerOptions: AddEventListenerOptions | undefined;
    if (optionsRef.current) {
      const { enabled: _enabled, ...rest } = optionsRef.current;
      if (Object.keys(rest).length > 0) listenerOptions = rest;
    }
    target.addEventListener(type, listener, listenerOptions);
    return () => {
      // removeEventListener matches on (type, listener, capture): a capture listener removed
      // without `true` would stay attached.
      if (capture) target.removeEventListener(type, listener, true);
      else target.removeEventListener(type, listener);
    };
  }, [targetKind, type, enabled, capture, passive, once, signal]);
}

/**
 * Subscribe to a window event for the component's lifetime (or while `options.enabled`).
 *
 * @param type - The event type to listen for
 * @param handler - The event handler; the latest one is always called
 * @param options - addEventListener options plus `enabled`
 */
export function useWindowEvent<K extends keyof WindowEventMap>(
  type: K,
  handler: (event: WindowEventMap[K]) => void,
  options?: UseEventOptions,
): void;
export function useWindowEvent<D = unknown>(
  type: string,
  handler: (event: CustomEvent<D>) => void,
  options?: UseEventOptions,
): void;
export function useWindowEvent(
  type: string,
  handler: (event: never) => void,
  options?: UseEventOptions,
): void {
  useEventListener("window", type, handler as (event: Event) => void, options);
}

/** `useWindowEvent` for `document` (click-outside, document-level keydown, drag tracking). */
export function useDocumentEvent<K extends keyof DocumentEventMap>(
  type: K,
  handler: (event: DocumentEventMap[K]) => void,
  options?: UseEventOptions,
): void;
export function useDocumentEvent<D = unknown>(
  type: string,
  handler: (event: CustomEvent<D>) => void,
  options?: UseEventOptions,
): void;
export function useDocumentEvent(
  type: string,
  handler: (event: never) => void,
  options?: UseEventOptions,
): void {
  useEventListener(
    "document",
    type,
    handler as (event: Event) => void,
    options,
  );
}

/**
 * Subscribe to multiple window events with automatic cleanup
 *
 * Usage:
 * ```tsx
 * useWindowEvents({
 *   keydown: handleKeyDown,
 *   resize: handleResize,
 *   focus: handleFocus,
 * });
 * ```
 */
export function useWindowEvents<K extends keyof WindowEventMap>(
  events: Partial<Record<K, (event: WindowEventMap[K]) => void>>,
  options?: AddEventListenerOptions,
): void {
  const handlerRefs = useRef(events);
  handlerRefs.current = events;

  useEffect(() => {
    const listeners: Array<{ type: string; listener: (event: Event) => void }> =
      [];

    for (const [type, _handler] of Object.entries(events)) {
      const eventListener = (event: Event) => {
        const currentHandler = handlerRefs.current[type as K];
        if (currentHandler) {
          (currentHandler as (event: Event) => void)(event);
        }
      };

      window.addEventListener(type, eventListener, options);
      listeners.push({ type, listener: eventListener });
    }

    return () => {
      for (const { type, listener } of listeners) {
        window.removeEventListener(type, listener);
      }
    };
  }, [events, options]);
}

/**
 * Subscribe to a table of window events by arbitrary name (e.g. the `menu-*` CustomEvents).
 *
 * Unlike `useWindowEvents` the names are plain strings and the table may be a fresh object each
 * render: listeners are (re)registered only when the set of names changes, and each one calls the
 * latest handler for its name via a ref (so no stale closures and no re-subscribe per render).
 * Cleanup removes every listener it added.
 */
export function useWindowEventMap(
  handlers: Readonly<Record<string, (event: Event) => void>>,
): void {
  const handlersRef = useRef(handlers);
  handlersRef.current = handlers;
  const namesKey = Object.keys(handlers).join("\n");

  useEffect(() => {
    const added: Array<[string, EventListener]> = [];
    for (const name of namesKey === "" ? [] : namesKey.split("\n")) {
      const listener: EventListener = (event) =>
        handlersRef.current[name]?.(event);
      window.addEventListener(name, listener);
      added.push([name, listener]);
    }
    return () => {
      for (const [name, listener] of added) {
        window.removeEventListener(name, listener);
      }
    };
  }, [namesKey]);
}

export default useWindowEvent;
