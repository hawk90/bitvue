/**
 * useAppFileOperations Hook Tests
 *
 * Covers the 2026-08-08 rewiring to `electronBridgeService` (bitvue-sidecar) — proves
 * `handleOpenFile`/`openFileAtPath`/`handleCloseFile` call the new bridge with the right
 * arguments and manage local state correctly, without needing a real Electron process (that's
 * covered separately by
 * `bitvue-desktop/electron/main.ts`'s selftest, which drives the real renderer/preload/sidecar
 * chain). `handleOpenDependentFile` (compare workspaces, docs/DEVELOPMENT_PHASES.md Phase 7.5)
 * was rewired for real 2026-08-19 -- `handleCloseFile` also calls `closeWorkspace()` now so an
 * active compare workspace doesn't keep rendering against a just-closed stream A.
 */

import { describe, it, expect, vi, beforeEach } from "vitest";
import { renderHook, act, waitFor } from "@testing-library/react";
import { useAppFileOperations } from "@/hooks/useAppFileOperations";

const mockSetFilePath = vi.fn();
const mockRefreshFrames = vi.fn().mockResolvedValue([]);
const mockClearData = vi.fn();
const mockSetCurrentFrameIndex = vi.fn();
const mockCreateWorkspace = vi.fn();
const mockCloseWorkspace = vi.fn();

vi.mock("@/contexts/StreamDataContext", () => ({
  useFileState: () => ({
    setFilePath: mockSetFilePath,
    refreshFrames: mockRefreshFrames,
    clearData: mockClearData,
  }),
  useCurrentFrame: () => ({
    currentFrameIndex: 0,
    setCurrentFrameIndex: mockSetCurrentFrameIndex,
  }),
}));

vi.mock("@/contexts/CompareContext", () => ({
  useCompare: () => ({
    createWorkspace: mockCreateWorkspace,
    closeWorkspace: mockCloseWorkspace,
  }),
}));

// Only `info` is observed (the "created successfully" line, #899); the rest stay silent.
const { logInfo } = vi.hoisted(() => ({ logInfo: vi.fn() }));
vi.mock("@/utils/logger", () => ({
  createLogger: () => ({
    info: logInfo,
    debug: vi.fn(),
    warn: vi.fn(),
    error: vi.fn(),
  }),
}));

const { openStream, closeStream, selectFrame, showOpenDialog, indexStream } =
  vi.hoisted(() => ({
    openStream: vi.fn(),
    closeStream: vi.fn(),
    selectFrame: vi.fn(),
    showOpenDialog: vi.fn(),
    indexStream: vi.fn(),
  }));

// The bridge calls are mocked; pure helpers such as `diagnosticMessage` stay real.
vi.mock("@/services/electronBridgeService", async (importOriginal) => ({
  ...(await importOriginal<
    typeof import("@/services/electronBridgeService")
  >()),
  openStream,
  closeStream,
  selectFrame,
  showOpenDialog,
  indexStream,
}));

/** A `DiagnosticAdded` event the way the sidecar writes it (`command_support.rs`
 *  `event_to_json`): the diagnostic is an object, not a string. */
const diagnosticEvent = (message: string) => ({
  type: "DiagnosticAdded",
  diagnostic: {
    id: 1,
    severity: "Error",
    message,
    category: "Container",
    offset_bytes: 0,
    timestamp_ms: 0,
    frame_index: null,
    count: 1,
    impact_score: 100,
  },
});

describe("useAppFileOperations", () => {
  const onError = vi.fn();
  const onCodecChange = vi.fn();

  beforeEach(() => {
    vi.clearAllMocks();
  });

  describe("handleOpenFile", () => {
    it("does nothing if the user cancels the dialog", async () => {
      showOpenDialog.mockResolvedValue(null);
      const { result } = renderHook(() =>
        useAppFileOperations({ onError, onCodecChange }),
      );

      await act(async () => {
        await result.current.handleOpenFile();
      });

      expect(openStream).not.toHaveBeenCalled();
      expect(result.current.fileInfo).toBeNull();
    });

    it("on success: calls openStream, then selectFrame(0), sets fileInfo/filePath, resets frame index", async () => {
      showOpenDialog.mockResolvedValue("/tmp/clip.ivf");
      openStream.mockResolvedValue({
        success: true,
        path: "/tmp/clip.ivf",
        events: [],
        error: undefined,
      });
      selectFrame.mockResolvedValue([
        { type: "SelectionUpdated", stream: "A" },
      ]);

      const { result } = renderHook(() =>
        useAppFileOperations({ onError, onCodecChange }),
      );

      await act(async () => {
        await result.current.handleOpenFile();
      });

      expect(openStream).toHaveBeenCalledWith("A", "/tmp/clip.ivf");
      expect(selectFrame).toHaveBeenCalledWith("A", 0);
      expect(mockSetFilePath).toHaveBeenCalledWith("/tmp/clip.ivf");
      expect(mockSetCurrentFrameIndex).toHaveBeenCalledWith(0);
      await waitFor(() => expect(result.current.fileInfo?.success).toBe(true));
      expect(result.current.fileInfo?.path).toBe("/tmp/clip.ivf");
    });

    it("on success: calls onFileOpened with the opened path (e.g. to record it as a recent file)", async () => {
      showOpenDialog.mockResolvedValue("/tmp/clip.ivf");
      openStream.mockResolvedValue({
        success: true,
        path: "/tmp/clip.ivf",
        events: [],
        error: undefined,
      });
      selectFrame.mockResolvedValue([
        { type: "SelectionUpdated", stream: "A" },
      ]);
      const onFileOpened = vi.fn();

      const { result } = renderHook(() =>
        useAppFileOperations({ onError, onCodecChange, onFileOpened }),
      );

      await act(async () => {
        await result.current.handleOpenFile();
      });

      expect(onFileOpened).toHaveBeenCalledWith("/tmp/clip.ivf");
    });

    it("on failure: does not call onFileOpened", async () => {
      showOpenDialog.mockResolvedValue("/tmp/clip.ivf");
      openStream.mockResolvedValue({
        success: false,
        path: undefined,
        events: [],
        error: "decode error",
      });
      const onFileOpened = vi.fn();

      const { result } = renderHook(() =>
        useAppFileOperations({ onError, onCodecChange, onFileOpened }),
      );

      await act(async () => {
        await result.current.handleOpenFile();
      });

      expect(onFileOpened).not.toHaveBeenCalled();
    });

    it("on success but selectFrame throwing: still succeeds (selection failure is non-blocking)", async () => {
      showOpenDialog.mockResolvedValue("/tmp/clip.ivf");
      openStream.mockResolvedValue({
        success: true,
        path: "/tmp/clip.ivf",
        events: [],
        error: undefined,
      });
      selectFrame.mockRejectedValue(new Error("sidecar not responding"));

      const { result } = renderHook(() =>
        useAppFileOperations({ onError, onCodecChange }),
      );

      await act(async () => {
        await result.current.handleOpenFile();
      });

      await waitFor(() => expect(result.current.fileInfo?.success).toBe(true));
      expect(onError).not.toHaveBeenCalledWith(
        expect.stringContaining("Open"),
        expect.anything(),
        expect.anything(),
      );
    });

    it("on failure (DiagnosticAdded-mapped error): sets filePath to null and calls onError", async () => {
      showOpenDialog.mockResolvedValue("/tmp/missing.ivf");
      openStream.mockResolvedValue({
        success: false,
        path: "/tmp/missing.ivf",
        events: [],
        error: "Failed to open file: No such file or directory",
      });

      const { result } = renderHook(() =>
        useAppFileOperations({ onError, onCodecChange }),
      );

      await act(async () => {
        await result.current.handleOpenFile();
      });

      expect(selectFrame).not.toHaveBeenCalled();
      expect(mockSetFilePath).toHaveBeenCalledWith(null);
      expect(onError).toHaveBeenCalledWith(
        "Failed to Open File",
        "Failed to open file: No such file or directory",
        "/tmp/missing.ivf",
      );
    });
  });

  describe("openFileAtPath", () => {
    it("opens a known path directly, without showing the file dialog", async () => {
      openStream.mockResolvedValue({
        success: true,
        path: "/tmp/clip.ivf",
        events: [],
        error: undefined,
      });
      selectFrame.mockResolvedValue([
        { type: "SelectionUpdated", stream: "A" },
      ]);

      const { result } = renderHook(() =>
        useAppFileOperations({ onError, onCodecChange }),
      );

      await act(async () => {
        await result.current.openFileAtPath("/tmp/clip.ivf");
      });

      expect(showOpenDialog).not.toHaveBeenCalled();
      expect(openStream).toHaveBeenCalledWith("A", "/tmp/clip.ivf");
      expect(selectFrame).toHaveBeenCalledWith("A", 0);
      await waitFor(() => expect(result.current.fileInfo?.success).toBe(true));
    });

    it("on failure: sets filePath to null and calls onError, same as handleOpenFile", async () => {
      openStream.mockResolvedValue({
        success: false,
        path: "/tmp/missing.ivf",
        events: [],
        error: "Failed to open file: No such file or directory",
      });

      const { result } = renderHook(() =>
        useAppFileOperations({ onError, onCodecChange }),
      );

      await act(async () => {
        await result.current.openFileAtPath("/tmp/missing.ivf");
      });

      expect(mockSetFilePath).toHaveBeenCalledWith(null);
      expect(onError).toHaveBeenCalledWith(
        "Failed to Open File",
        "Failed to open file: No such file or directory",
        "/tmp/missing.ivf",
      );
    });
  });

  describe("handleCloseFile", () => {
    it("calls closeStream and resets local state", async () => {
      closeStream.mockResolvedValue([{ type: "ModelUpdated", stream: "A" }]);
      const { result } = renderHook(() =>
        useAppFileOperations({ onError, onCodecChange }),
      );

      await act(async () => {
        await result.current.handleCloseFile();
      });

      expect(closeStream).toHaveBeenCalledWith("A");
      expect(mockSetFilePath).toHaveBeenCalledWith(null);
      expect(mockSetCurrentFrameIndex).toHaveBeenCalledWith(0);
      expect(mockClearData).toHaveBeenCalled();
      expect(mockCloseWorkspace).toHaveBeenCalled();
      expect(onCodecChange).toHaveBeenCalledWith(null);
    });

    it("reports an error via onError if closeStream rejects", async () => {
      closeStream.mockRejectedValue(new Error("sidecar exited"));
      const { result } = renderHook(() =>
        useAppFileOperations({ onError, onCodecChange }),
      );

      await act(async () => {
        await result.current.handleCloseFile();
      });

      expect(onError).toHaveBeenCalledWith(
        "Failed to Close File",
        "sidecar exited",
      );
    });
  });

  describe("handleOpenDependentFile", () => {
    // `clearAllMocks` keeps queued once-values; drop them so one test cannot feed the next.
    beforeEach(() => {
      openStream.mockReset();
      showOpenDialog.mockReset();
      indexStream.mockReset();
    });

    /** Opens stream A for real (through the mocked bridge) so the dependent open's precondition
     *  holds, then picks `pathB` in the second dialog. */
    async function openAThenB(
      pathB: string,
      openB: { success: boolean; error?: string },
    ) {
      showOpenDialog
        .mockResolvedValueOnce("/tmp/a.ivf")
        .mockResolvedValueOnce(pathB);
      openStream
        .mockResolvedValueOnce({
          success: true,
          path: "/tmp/a.ivf",
          events: [],
          error: undefined,
        })
        .mockResolvedValueOnce({ path: pathB, events: [], ...openB });
      const hook = renderHook(() =>
        useAppFileOperations({ onError, onCodecChange }),
      );
      await act(async () => {
        await hook.result.current.handleOpenFile();
      });
      await waitFor(() =>
        expect(hook.result.current.fileInfo?.success).toBe(true),
      );
      await act(async () => {
        await hook.result.current.handleOpenDependentFile();
      });
      return hook.result;
    }

    it("shows the message of a diagnostic from indexing stream B, not [object Object] (#745)", async () => {
      indexStream.mockResolvedValue([
        diagnosticEvent("unsupported container: not IVF"),
      ]);

      const result = await openAThenB("/tmp/b.ivf", { success: true });

      expect(result.current.openError).toBe("unsupported container: not IVF");
      expect(mockCreateWorkspace).not.toHaveBeenCalled();
    });

    it("shows stream B's open error and does not index it", async () => {
      const result = await openAThenB("/tmp/b.ivf", {
        success: false,
        error: "Failed to open file: No such file or directory (os error 2)",
      });

      expect(result.current.openError).toBe(
        "Failed to open file: No such file or directory (os error 2)",
      );
      expect(indexStream).not.toHaveBeenCalled();
      expect(mockCreateWorkspace).not.toHaveBeenCalled();
    });

    it("creates the compare workspace when B opens and indexes cleanly", async () => {
      indexStream.mockResolvedValue([{ type: "ModelUpdated", stream: "B" }]);
      mockCreateWorkspace.mockResolvedValue(null);

      const result = await openAThenB("/tmp/b.ivf", { success: true });

      expect(openStream).toHaveBeenLastCalledWith("B", "/tmp/b.ivf");
      expect(indexStream).toHaveBeenCalledWith("B");
      expect(mockCreateWorkspace).toHaveBeenCalledTimes(1);
      expect(result.current.openError).toBeNull();
      expect(logInfo).toHaveBeenCalledWith(
        expect.stringMatching(/Compare workspace created successfully/),
      );
    });

    it("a failed workspace creation is shown, not logged as created (#899)", async () => {
      indexStream.mockResolvedValue([{ type: "ModelUpdated", stream: "B" }]);
      mockCreateWorkspace.mockResolvedValue(
        "bitvue-sidecar request failed [NO_STREAM]: stream B is not open",
      );

      const result = await openAThenB("/tmp/b.ivf", { success: true });

      expect(mockCreateWorkspace).toHaveBeenCalledTimes(1);
      expect(result.current.openError).toBe(
        "Could not compare with /tmp/b.ivf: bitvue-sidecar request failed [NO_STREAM]: stream B is not open",
      );
      expect(logInfo).not.toHaveBeenCalledWith(
        expect.stringMatching(/created successfully/),
      );
    });

    it("the next dependent open clears the previous failure when it starts (#899)", async () => {
      indexStream.mockResolvedValue([{ type: "ModelUpdated", stream: "B" }]);
      mockCreateWorkspace.mockResolvedValueOnce("boom");
      const result = await openAThenB("/tmp/b.ivf", { success: true });
      expect(result.current.openError).toMatch(/boom/);

      // The dialog is cancelled this time: the old failure is gone all the same.
      showOpenDialog.mockResolvedValueOnce(null);
      await act(async () => {
        await result.current.handleOpenDependentFile();
      });
      expect(result.current.openError).toBeNull();
    });
  });
});
