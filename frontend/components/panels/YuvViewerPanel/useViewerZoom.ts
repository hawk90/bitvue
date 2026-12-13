/**
 * Player zoom: canvas zoom/pan/drag, the Fit / 100% / 200% presets and the default fit mode
 * (#952) that follows the canvas area and frame size until an explicit zoom.
 */

import { useCallback, useRef, useState } from "react";
import { useCanvasInteraction } from "../../../hooks/useCanvasInteraction";
import { useFitZoom } from "../../../hooks/useFitZoom";
import { ZOOM } from "../../../constants/ui";

interface UseViewerZoomOptions {
  /** Logical frame size, the same fallback chain VideoCanvas uses. */
  frameWidth: number;
  frameHeight: number;
  /** Changes when the canvas container is replaced (analysis views unmount VideoCanvas). */
  remountKey: unknown;
}

export function useViewerZoom({
  frameWidth,
  frameHeight,
  remountKey,
}: UseViewerZoomOptions) {
  // Canvas interaction (zoom, pan, drag)
  const {
    zoom,
    pan,
    isDragging,
    zoomIn: zoomInRaw,
    zoomOut: zoomOutRaw,
    resetZoom: resetZoomRaw,
    setZoom,
    setPan,
    handlers: canvasHandlers,
  } = useCanvasInteraction({
    minZoom: ZOOM.MIN,
    maxZoom: ZOOM.MAX,
    zoomStep: ZOOM.STEP,
    requireModifierKey: true,
  });

  // INT-01: Fit/100%/200% zoom presets (previously documented-but-empty `1`/`2`/`3` shortcut
  // stubs in keyboardShortcuts.ts -- see useViewerKeyboard for the real bindings). "Fit"
  // needs the canvas container's actual on-screen size, which only VideoCanvas's DOM owns --
  // measured via this ref rather than duplicating VideoCanvas's own layout.
  const canvasContainerRef = useRef<HTMLDivElement>(null);

  // #952: the player starts in "fit" mode -- the zoom follows the area's size (window resize,
  // panel drag, toolbar wrap) and the frame size, so the whole picture is always visible. Any
  // explicit zoom (+/-, 100%, 200%, reset, Ctrl+wheel) leaves fit mode; Fit (key "1") returns.
  // At a fixed 100% the default window cut the bottom of a 320x240 clip and the minimum window
  // showed less than half of it.
  const [fitMode, setFitMode] = useState(true);

  const fitTo = useCallback(
    (fitZoom: number) => {
      setZoom(fitZoom);
      setPan({ x: 0, y: 0 });
    },
    [setZoom, setPan],
  );

  // Fit mode: refit whenever the canvas area or the frame size changes. `currentMode` is the
  // remount key because the analysis views (F5 etc.) unmount VideoCanvas and with it the
  // container this observes; coming back mounts a new one.
  const applyFit = useFitZoom({
    containerRef: canvasContainerRef,
    frameWidth,
    frameHeight,
    active: fitMode,
    onFit: fitTo,
    remountKey,
  });

  const zoomToFit = useCallback(() => {
    setFitMode(true);
    applyFit();
  }, [applyFit]);

  const zoomIn = useCallback(() => {
    setFitMode(false);
    zoomInRaw();
  }, [zoomInRaw]);

  const zoomOut = useCallback(() => {
    setFitMode(false);
    zoomOutRaw();
  }, [zoomOutRaw]);

  const resetZoom = useCallback(() => {
    setFitMode(false);
    resetZoomRaw();
  }, [resetZoomRaw]);

  const zoomTo100 = useCallback(() => {
    setFitMode(false);
    setZoom(1);
    setPan({ x: 0, y: 0 });
  }, [setZoom, setPan]);

  const zoomTo200 = useCallback(() => {
    setFitMode(false);
    setZoom(Math.min(ZOOM.MAX, 2));
    setPan({ x: 0, y: 0 });
  }, [setZoom, setPan]);

  // Ctrl/Cmd+wheel zooms (useCanvasInteraction); a plain wheel does not, so it keeps fit mode.
  const handleCanvasWheel = useCallback(
    (e: React.WheelEvent | WheelEvent) => {
      if (e.ctrlKey || e.metaKey) setFitMode(false);
      canvasHandlers.onWheel(e);
    },
    [canvasHandlers],
  );

  return {
    zoom,
    pan,
    isDragging,
    canvasHandlers,
    canvasContainerRef,
    zoomIn,
    zoomOut,
    resetZoom,
    zoomToFit,
    zoomTo100,
    zoomTo200,
    handleCanvasWheel,
  };
}
