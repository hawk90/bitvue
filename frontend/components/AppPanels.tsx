/**
 * The main window's dock panels: each panel wrapped to read its data from context and to sit in
 * its own PanelErrorBoundary, and the stable panel lists App.tsx hands to DockableLayout.
 */

import { memo, useMemo } from "react";
import { frameInfoToGraphFrame } from "../services/electronBridgeService";
import { PanelErrorBoundary } from "./PanelErrorBoundary";
import {
  useFrameData,
  useCurrentFrame,
  useFileState,
} from "../contexts/StreamDataContext";
import { useCompare } from "../contexts/CompareContext";
import CompareWorkspace from "./CompareWorkspace/CompareWorkspace";
import {
  FilmstripPanel,
  YuvViewerPanel,
  StreamTreePanel,
  SyntaxDetailPanel,
  SelectionInfoPanel,
  UnitHexPanel,
  StatisticsPanel,
  BitrateGraphPanel,
  InfoPanel,
  DetailsPanel,
  YuvDiffPanel,
  DiagnosticsPanel,
  bridgeDiagnosticToDiagnostic,
} from "./panels";

// Stable panel component wrappers — defined at module level (not inside AppContent) to avoid remounting. Each is also
// wrapped in its own PanelErrorBoundary (EDGE-01) so a render-time throw in one panel can't take
// down the whole app -- see that component's doc.
const StreamTreePanelWrapper = memo(function StreamTreePanelWrapper() {
  return (
    <PanelErrorBoundary panelName="Stream">
      <StreamTreePanel />
    </PanelErrorBoundary>
  );
});
const SyntaxDetailPanelWrapper = memo(function SyntaxDetailPanelWrapper() {
  return (
    <PanelErrorBoundary panelName="Syntax">
      <SyntaxDetailPanel />
    </PanelErrorBoundary>
  );
});
const SelectionInfoPanelWrapper = memo(function SelectionInfoPanelWrapper() {
  return (
    <PanelErrorBoundary panelName="Selection">
      <SelectionInfoPanel />
    </PanelErrorBoundary>
  );
});
const UnitHexPanelWrapper = memo(function UnitHexPanelWrapper() {
  return (
    <PanelErrorBoundary panelName="Unit HEX">
      <UnitHexPanel />
    </PanelErrorBoundary>
  );
});
const StatisticsPanelWrapper = memo(function StatisticsPanelWrapper() {
  const { streamInfo } = useFrameData();
  return (
    <PanelErrorBoundary panelName="Stats">
      <StatisticsPanel frameRate={streamInfo?.frameRate ?? undefined} />
    </PanelErrorBoundary>
  );
});
/** Reuses the frames FrameDataContext already holds -- the panel is only mounted once a file is
 *  open and indexed, so it needs no request of its own. */
const BitrateGraphPanelFromContext = memo(
  function BitrateGraphPanelFromContext() {
    const { frames, streamInfo } = useFrameData();
    const graphFrames = useMemo(
      () => frames.map(frameInfoToGraphFrame),
      [frames],
    );
    return (
      <PanelErrorBoundary panelName="Bitrate">
        <BitrateGraphPanel
          frames={graphFrames}
          frameRate={streamInfo?.frameRate}
        />
      </PanelErrorBoundary>
    );
  },
);
const DiagnosticsPanelWrapper = memo(function DiagnosticsPanelWrapper() {
  const { diagnostics } = useFileState();
  const mappedDiagnostics = useMemo(
    () => diagnostics.map(bridgeDiagnosticToDiagnostic),
    [diagnostics],
  );
  return (
    <PanelErrorBoundary panelName="Diagnostics">
      <DiagnosticsPanel diagnostics={mappedDiagnostics} />
    </PanelErrorBoundary>
  );
});

/**
 * Stable main view component — reads current frame data from context.
 * Defined outside AppContent so it has a stable identity and never causes remounting.
 */
export const MainViewFromContext = memo(function MainViewFromContext() {
  const { frames } = useFrameData();
  const { currentFrameIndex, setCurrentFrameIndex } = useCurrentFrame();
  return (
    <PanelErrorBoundary panelName="Player">
      <YuvViewerPanel
        currentFrameIndex={currentFrameIndex}
        totalFrames={frames.length}
        onFrameChange={setCurrentFrameIndex}
      />
    </PanelErrorBoundary>
  );
});

/** Stable compare workspace — reads workspace/frame state from CompareContext + the main
 *  stream's own frame position (stream A IS the primary stream the rest of the app already
 *  tracks, so frame-A navigation here drives the same `currentFrameIndex` everything else uses,
 *  not a disconnected second position). */
export const CompareWorkspaceFromContext = memo(
  function CompareWorkspaceFromContext() {
    const { frames } = useFrameData();
    const { currentFrameIndex, setCurrentFrameIndex } = useCurrentFrame();
    const { framesB, currentFrameB, setFrameB } = useCompare();
    return (
      <PanelErrorBoundary panelName="Compare">
        <CompareWorkspace
          framesA={frames}
          framesB={framesB}
          currentFrameA={currentFrameIndex}
          currentFrameB={currentFrameB}
          onFrameChangeA={setCurrentFrameIndex}
          onFrameChangeB={setFrameB}
        />
      </PanelErrorBoundary>
    );
  },
);

/** Stable filmstrip panel — reads frames from context */
const FilmstripPanelFromContext = memo(function FilmstripPanelFromContext() {
  const { frames } = useFrameData();
  return (
    <PanelErrorBoundary panelName="Filmstrip">
      <FilmstripPanel frames={frames} />
    </PanelErrorBoundary>
  );
});

/** Stable info panel — reads state from context */
const InfoPanelFromContext = memo(function InfoPanelFromContext() {
  const { frames } = useFrameData();
  const { currentFrameIndex } = useCurrentFrame();
  const { filePath } = useFileState();
  return (
    <PanelErrorBoundary panelName="Info">
      <InfoPanel
        filePath={filePath ?? undefined}
        frameCount={frames.length}
        currentFrameIndex={currentFrameIndex}
        currentFrame={frames[currentFrameIndex] || null}
      />
    </PanelErrorBoundary>
  );
});

/** Stable details panel — reads current frame from context */
const DetailsPanelFromContext = memo(function DetailsPanelFromContext() {
  const { frames } = useFrameData();
  const { currentFrameIndex } = useCurrentFrame();
  return (
    <PanelErrorBoundary panelName="Details">
      <DetailsPanel frame={frames[currentFrameIndex] || null} />
    </PanelErrorBoundary>
  );
});

/** Stable YUV diff panel — reads frame index and provides jump callback */
const YuvDiffPanelFromContext = memo(function YuvDiffPanelFromContext() {
  const { currentFrameIndex, setCurrentFrameIndex } = useCurrentFrame();
  return (
    <PanelErrorBoundary panelName="YUV Diff">
      <YuvDiffPanel
        currentFrameIndex={currentFrameIndex}
        onJumpToFrame={setCurrentFrameIndex}
      />
    </PanelErrorBoundary>
  );
});

// Stable top panels config
export const TOP_PANELS = [
  {
    id: "filmstrip",
    title: "Filmstrip",
    component: FilmstripPanelFromContext,
    icon: "media",
  },
];

// Stable bottom row panels config
export const BOTTOM_ROW_PANELS = [
  {
    id: "info",
    title: "Info",
    component: InfoPanelFromContext,
    icon: "info",
  },
  {
    id: "details",
    title: "Details",
    component: DetailsPanelFromContext,
    icon: "list-tree",
  },
  {
    id: "stats",
    title: "Stats",
    component: StatisticsPanelWrapper,
    icon: "graph",
  },
  {
    id: "bitrate",
    title: "Bitrate",
    component: BitrateGraphPanelFromContext,
    icon: "pulse",
  },
  {
    id: "diagnostics",
    title: "Diagnostics",
    component: DiagnosticsPanelWrapper,
    icon: "warning",
  },
];

// Stable left panels config — never changes
// Stream Tree is pinned (always visible) rather than a tab -- per the UX_PARITY_MATRIX.md W0
// wireframe spec, Tree and Inspectors are separate simultaneous regions, not one single-select
// tab strip. The other four (Syntax/Selection/Unit HEX/YUV Diff) are genuinely interchangeable
// "inspect the current selection" views and stay tabbed below it.
export const STREAM_PANEL = {
  id: "stream",
  title: "Stream",
  component: StreamTreePanelWrapper,
  icon: "symbol-tree",
};

export const LEFT_PANELS = [
  {
    id: "syntax",
    title: "Syntax",
    component: SyntaxDetailPanelWrapper,
    icon: "code",
  },
  {
    id: "selection",
    title: "Selection",
    component: SelectionInfoPanelWrapper,
    icon: "info",
  },
  {
    id: "hex",
    title: "Unit HEX",
    component: UnitHexPanelWrapper,
    icon: "file-code",
  },
  {
    id: "yuv-diff",
    title: "YUV Diff",
    component: YuvDiffPanelFromContext,
    icon: "diff",
  },
];
