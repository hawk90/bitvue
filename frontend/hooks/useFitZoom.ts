/**
 * Keeps a picture fitted to its box (#952; shared with the compare players, #969).
 *
 * While `active`, calls `onFit(zoom)` with `computeFitZoom(box, frame)` now and whenever the box
 * referenced by `containerRef` changes size (window resize, panel drag, toolbar wrap) or the frame
 * size changes. A box with no usable size (hidden, not laid out) leaves the zoom alone.
 *
 * `remountKey`: change it when the measured element is replaced (the player's analysis views
 * mount their own box), so the observer follows the new one.
 *
 * Returns the one-shot fit, for a "Fit" button.
 */
import { useCallback, useEffect, type RefObject } from "react";
import { computeFitZoom } from "../utils/fitZoom";
import { ZOOM } from "../constants/ui";

export interface UseFitZoomOptions {
  containerRef: RefObject<HTMLElement | null>;
  frameWidth: number;
  frameHeight: number;
  active: boolean;
  onFit: (zoom: number) => void;
  remountKey?: unknown;
  minZoom?: number;
  maxZoom?: number;
}

export function useFitZoom({
  containerRef,
  frameWidth,
  frameHeight,
  active,
  onFit,
  remountKey,
  minZoom = ZOOM.MIN,
  maxZoom = ZOOM.MAX,
}: UseFitZoomOptions): () => void {
  const applyFit = useCallback(() => {
    const container = containerRef.current;
    if (!container) return;
    const fitZoom = computeFitZoom(
      { width: container.clientWidth, height: container.clientHeight },
      { width: frameWidth, height: frameHeight },
      minZoom,
      maxZoom,
    );
    if (fitZoom !== null) onFit(fitZoom);
  }, [containerRef, frameWidth, frameHeight, minZoom, maxZoom, onFit]);

  useEffect(() => {
    if (!active) return;
    applyFit();
    const container = containerRef.current;
    if (!container || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => applyFit());
    observer.observe(container);
    return () => observer.disconnect();
  }, [active, applyFit, containerRef, remountKey]);

  return applyFit;
}
