/**
 * Filmstrip Component
 *
 * Main filmstrip component that orchestrates different view modes
 * Refactored to use useFilmstripState hook for better separation of concerns
 */

import { useState, useCallback, useEffect, useRef, useMemo, memo } from "react";
import { VIRTUALIZATION_THRESHOLD } from "../constants/ui";
import { createPortal } from "react-dom";
import { useSelection } from "../contexts/SelectionContext";
import { FilmstripDropdown, DisplayView } from "./FilmstripDropdown";
import { FrameSizesLegend } from "./FrameSizesLegend";
import ThumbnailsView from "./Filmstrip/views/ThumbnailsView";
import VirtualizedThumbnailsView from "./Filmstrip/views/VirtualizedThumbnailsView";
import FrameSizesView from "./Filmstrip/views/FrameSizesView";
import BPyramidView from "./Filmstrip/views/BPyramidView";
import { MinimapView } from "./MinimapView";
import { FilmstripTooltip } from "./FilmstripTooltip";
import { EnhancedView } from "./EnhancedView";
import { HRDBufferPanel } from "./panels/HRDBufferPanel";
import { useFilmstripState } from "./useFilmstripState";
import { hrdPanelModel, useHrdInfo } from "../hooks/useHrdInfo";
import {
  getFrameTypeColorClass,
  getFrameTypeColor,
  type FrameInfo,
} from "../types/video";
import "./Filmstrip/Filmstrip.css";

interface FilmstripProps {
  frames: FrameInfo[];
  /** `false` when the stream's codec has no decoder in this build: thumbnails are not
   *  requested (the frames show their type placeholder). */
  thumbnailsAvailable?: boolean;
  className?: string;
  viewMode?:
    | "overview"
    | "coding"
    | "prediction"
    | "transform"
    | "qp"
    | "mv"
    | "reference";
  onViewModeChange?: (
    mode:
      | "overview"
      | "coding"
      | "prediction"
      | "transform"
      | "qp"
      | "mv"
      | "reference",
  ) => void;
}

function Filmstrip({
  frames,
  thumbnailsAvailable = true,
  className = "",
  viewMode: _viewMode = "overview",
  onViewModeChange: _onViewModeChange,
}: FilmstripProps) {
  const { selection, setFrameSelection } = useSelection();
  const [displayView, setDisplayView] = useState<DisplayView>("thumbnails");
  const [scrollRef, setScrollRef] = useState<HTMLDivElement | null>(null);
  const [showingReferences, setShowingReferences] = useState(false);
  const [bpyramidShowAllArrows, setBpyramidShowAllArrows] = useState(false);

  const useVirtualizedView = frames.length >= VIRTUALIZATION_THRESHOLD;
  // The decoder model is a property of the stream, fetched only for the HRD view (#538).
  const hrdModel = hrdPanelModel(
    useHrdInfo(
      displayView === "hrdbuffer" && frames.length > 0,
      `${frames.length}:${frames[0]?.size ?? 0}`,
    ),
  );

  const visibleFrameTypes = useMemo(() => new Set(["I", "P", "B"]), []);

  const [sizeMetrics, setSizeMetrics] = useState({
    showBitrateBar: true,
    showBitrateCurve: false,
    showAvgSize: false,
    showMinSize: false,
    showMaxSize: false,
    showMovingAvg: false,
    showBlockMinQP: false,
    showBlockMaxQP: false,
  });

  // The Frame Sizes series panel starts closed and opens from a header button: open by default
  // it covered the player toolbar's overlay and zoom buttons (#712).
  const [seriesOpen, setSeriesOpen] = useState(false);
  const seriesButtonRef = useRef<HTMLButtonElement>(null);

  const currentFrameIndex = selection?.frame?.frameIndex ?? 0;

  // Use extracted state management hook
  const {
    thumbnails,
    loadingThumbnails,
    expandedFrameIndex,
    hoveredFrame,
    mousePosition,
    maxSize,
    loadThumbnails,
    handleToggleExpansion,
    handleHoverFrame,
  } = useFilmstripState({
    frames,
    displayView,
    thumbnailsAvailable,
  });

  // Handle reference expansion display
  const shouldShowReferences = useMemo(() => {
    const currentFrame = frames[currentFrameIndex];
    return currentFrame?.ref_frames && currentFrame.ref_frames.length > 0;
  }, [currentFrameIndex, frames]);

  useEffect(() => {
    if (shouldShowReferences) {
      setShowingReferences(true);
      const timer = setTimeout(() => setShowingReferences(false), 50);
      return () => clearTimeout(timer);
    } else {
      setShowingReferences(false);
    }
  }, [shouldShowReferences, currentFrameIndex]);

  const effectiveExpandedIndex = shouldShowReferences
    ? currentFrameIndex
    : expandedFrameIndex;

  // Setup IntersectionObserver for lazy loading thumbnails (only for non-virtualized view)
  useEffect(() => {
    // Virtualized view handles its own visibility-based loading
    if (
      useVirtualizedView ||
      displayView !== "thumbnails" ||
      frames.length === 0 ||
      !scrollRef
    )
      return;

    const observer = new IntersectionObserver(
      (entries) => {
        entries.forEach((entry) => {
          if (entry.isIntersecting) {
            const frameIndex = parseInt(
              entry.target.getAttribute("data-frame-index") || "0",
              10,
            );
            if (!isNaN(frameIndex)) {
              loadThumbnails([frameIndex]);
            }
          }
        });
      },
      { root: scrollRef, rootMargin: "200px" },
    );

    const frameElements = scrollRef.querySelectorAll("[data-frame-index]");
    frameElements.forEach((el) => observer.observe(el));

    return () => {
      observer.disconnect();
    };
  }, [
    displayView,
    frames.length,
    scrollRef,
    loadThumbnails,
    useVirtualizedView,
  ]);

  // Auto-scroll to current frame
  useEffect(() => {
    if (scrollRef && frames.length > 0) {
      const frameEl = scrollRef.querySelector(
        `[data-frame-index="${currentFrameIndex}"]`,
      );
      if (frameEl) {
        frameEl.scrollIntoView({
          behavior: "smooth",
          block: "nearest",
          inline: "center",
        });
      }
    }
  }, [currentFrameIndex, scrollRef, frames.length, displayView]);

  const handleFrameClick = useCallback(
    (frameIndex: number) => {
      setFrameSelection({ stream: "A", frameIndex }, "filmstrip");
    },
    [setFrameSelection],
  );

  const handleToggleBpyramidShowAllArrows = useCallback(() => {
    setBpyramidShowAllArrows((prev) => !prev);
  }, []);

  const toggleMetric = useCallback((metric: keyof typeof sizeMetrics) => {
    setSizeMetrics((prev) => ({
      ...prev,
      [metric]: !prev[metric],
    }));
  }, []);

  // Calculate referenced frame indices for highlighting
  const referencedFrameIndices = useMemo(() => {
    if (effectiveExpandedIndex === null) return new Set<number>();
    const frame = frames[effectiveExpandedIndex];
    if (!frame?.ref_frames) return new Set<number>();
    return new Set(frame.ref_frames);
  }, [effectiveExpandedIndex, frames]);

  return (
    <div
      className={`filmstrip ${className} ${showingReferences ? "showing-references" : ""} ${displayView === "bpyramid" && bpyramidShowAllArrows ? "bpyramid-all-arrows-mode" : ""} ${displayView === "enhanced" ? "enhanced-view-mode" : ""} ${displayView === "hrdbuffer" ? "hrdbuffer-view-mode" : ""}`}
    >
      {/* Filmstrip Header */}
      <div
        className="filmstrip-header"
        role="region"
        aria-label="Filmstrip controls"
      >
        <div className="filmstrip-title">
          <span className="codicon codicon-film" aria-hidden="true"></span>
          Filmstrip
          <span className="filmstrip-count">({frames.length} frames)</span>
        </div>

        <div className="filmstrip-info" role="status" aria-live="polite">
          {displayView === "sizes" && frames.length > 0 && (
            <button
              ref={seriesButtonRef}
              type="button"
              className="filmstrip-dropdown-trigger"
              aria-expanded={seriesOpen}
              aria-label="Frame Sizes series"
              title="Choose the series drawn in Frame Sizes"
              onClick={() => setSeriesOpen((open) => !open)}
            >
              <span>Series</span>
              <span
                className="codicon codicon-chevron-down"
                aria-hidden="true"
              />
            </button>
          )}
          {frames.length > 0 && (
            <span className="filmstrip-current">Frame {currentFrameIndex}</span>
          )}

          <FilmstripDropdown
            displayView={displayView}
            onViewChange={setDisplayView}
          />
        </div>
      </div>

      {/* Filmstrip Content */}
      <div
        className={`filmstrip-content ${showingReferences ? "showing-reference-lines" : ""}`}
        ref={setScrollRef}
        role="region"
        aria-label="Filmstrip content"
        aria-live="polite"
      >
        {frames.length === 0 ? (
          <div
            className="filmstrip-empty"
            role="status"
            aria-label="No frames loaded"
          >
            <span
              className="codicon codicon-film-strip"
              aria-hidden="true"
            ></span>
            <p>No frames loaded</p>
            <p className="hint">Open a video file to see the filmstrip</p>
          </div>
        ) : displayView === "thumbnails" ? (
          useVirtualizedView ? (
            <VirtualizedThumbnailsView
              frames={frames}
              currentFrameIndex={currentFrameIndex}
              thumbnails={thumbnails}
              loadingThumbnails={loadingThumbnails}
              referencedFrameIndices={referencedFrameIndices}
              expandedFrameIndex={expandedFrameIndex}
              onFrameClick={handleFrameClick}
              onToggleReferenceExpansion={handleToggleExpansion}
              onHoverFrame={handleHoverFrame}
              getFrameTypeColorClass={getFrameTypeColorClass}
              loadThumbnails={loadThumbnails}
            />
          ) : (
            <ThumbnailsView
              frames={frames}
              currentFrameIndex={currentFrameIndex}
              thumbnails={thumbnails}
              loadingThumbnails={loadingThumbnails}
              referencedFrameIndices={referencedFrameIndices}
              expandedFrameIndex={expandedFrameIndex}
              onFrameClick={handleFrameClick}
              onToggleReferenceExpansion={handleToggleExpansion}
              onHoverFrame={handleHoverFrame}
              getFrameTypeColorClass={getFrameTypeColorClass}
            />
          )
        ) : displayView === "sizes" ? (
          <>
            <FrameSizesView
              frames={frames}
              maxSize={maxSize}
              currentFrameIndex={currentFrameIndex}
              visibleFrameTypes={visibleFrameTypes}
              onFrameClick={handleFrameClick}
              getFrameTypeColorClass={getFrameTypeColorClass}
              sizeMetrics={sizeMetrics}
            />
            {seriesOpen &&
              createPortal(
                <FrameSizesLegend
                  sizeMetrics={sizeMetrics}
                  onToggleMetric={toggleMetric}
                  anchorRef={seriesButtonRef}
                />,
                document.body,
              )}
          </>
        ) : displayView === "bpyramid" ? (
          <BPyramidView
            frames={frames}
            currentFrameIndex={currentFrameIndex}
            onFrameClick={handleFrameClick}
            getFrameTypeColorClass={getFrameTypeColorClass}
            showAllArrows={bpyramidShowAllArrows}
            onToggleShowAllArrows={handleToggleBpyramidShowAllArrows}
          />
        ) : displayView === "hrdbuffer" ? (
          <HRDBufferPanel
            currentFrameIndex={currentFrameIndex}
            model={hrdModel.model}
            unavailableReason={hrdModel.unavailableReason}
          />
        ) : displayView === "enhanced" ? (
          <EnhancedView
            frames={frames}
            currentFrameIndex={currentFrameIndex}
            thumbnails={thumbnails}
            loadingThumbnails={loadingThumbnails}
            onFrameClick={handleFrameClick}
            onHoverFrame={handleHoverFrame}
          />
        ) : (
          <MinimapView
            frames={frames}
            currentFrameIndex={currentFrameIndex}
            onFrameClick={handleFrameClick}
            getFrameTypeColorClass={getFrameTypeColorClass}
            getFrameTypeColor={getFrameTypeColor}
          />
        )}
      </div>

      {/* Custom Tooltip */}
      {hoveredFrame && mousePosition && (
        <FilmstripTooltip
          frame={hoveredFrame}
          x={mousePosition.x}
          y={mousePosition.y}
          placement={mousePosition.placement}
        />
      )}
    </div>
  );
}

// Named export for direct use in tests
export { Filmstrip };

// Export as default for backward compatibility
export default memo(Filmstrip);
