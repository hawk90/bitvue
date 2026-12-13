/**
 * The player's right-click menu (Phase 7.6, "Player" scope -- see ContextMenu component doc) and
 * block selection by click.
 */

import { useCallback, useState } from "react";
import {
  getContextMenuItems,
  type ContextMenuItemWire,
} from "../../../services/electronBridgeService";
import { useExportEvidenceBundle } from "../../../hooks/useExportEvidenceBundle";
import { useSelection } from "../../../contexts/SelectionContext";
import type { SpatialBlockRect } from "../../../utils/spatialBlockHitTest";

export interface PlayerContextMenuState {
  x: number;
  y: number;
  items: ContextMenuItemWire[];
}

export function usePlayerContextMenu(currentFrameIndex: number) {
  const exportEvidence = useExportEvidenceBundle();
  const { selection, setSpatialBlockSelection } = useSelection();
  const [contextMenu, setContextMenu] = useState<PlayerContextMenuState | null>(
    null,
  );

  const handleCanvasContextMenu = useCallback(
    (event: React.MouseEvent) => {
      event.preventDefault();
      // Same has_selection/has_byte_range convention as Timeline.tsx/HexViewTab.tsx.
      const hasSelection = selection?.frame?.frameIndex !== undefined;
      const hasByteRange = selection?.bitRange != null;
      const x = event.clientX;
      const y = event.clientY;
      getContextMenuItems("Player", hasSelection, hasByteRange)
        .then((items) => setContextMenu({ x, y, items }))
        .catch(() => setContextMenu(null));
    },
    [selection],
  );

  // INT-01: click (not drag-pan) -> spatialBlock select, completing one of the two missing legs
  // of IA_TRISYNC_PANELS_PRESENT's Player row.
  const handleSpatialBlockClick = useCallback(
    (block: SpatialBlockRect) => {
      setSpatialBlockSelection(block, currentFrameIndex, "main");
    },
    [setSpatialBlockSelection, currentFrameIndex],
  );

  const handleContextMenuSelect = useCallback(
    (command: string) => {
      if (command === "Export.EvidenceBundle") {
        void exportEvidence();
      } else if (command === "Copy.Selection") {
        // Copies the currently *selected* (clicked, persisted) block -- not whatever pixel is
        // transiently under the cursor, which the INT-01 hover tooltip shows but has no
        // click-triggered mechanism to copy (see PARITY_CHECKLIST.md INT-01 note).
        const block = selection?.temporal?.block;
        const frameIndex = selection?.frame?.frameIndex;
        if (block) {
          void navigator.clipboard.writeText(
            `Frame ${frameIndex ?? "?"}: block ${block.w}x${block.h} @ (${block.x}, ${block.y})`,
          );
        }
      }
      // Toggle.DetailMode isn't wired to a real action yet -- deliberately out of scope for this
      // pass (see Phase 7.6 doc).
    },
    [exportEvidence, selection],
  );

  const closeContextMenu = useCallback(() => setContextMenu(null), []);

  return {
    contextMenu,
    closeContextMenu,
    handleCanvasContextMenu,
    handleSpatialBlockClick,
    handleContextMenuSelect,
  };
}
