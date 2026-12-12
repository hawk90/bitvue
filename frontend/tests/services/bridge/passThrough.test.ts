/**
 * The small bridge modules -- core (requireBridge / hasElectronBridge / setHasOpenFile),
 * windowLifecycle, evidenceExport, fileExport: arguments forwarded, cancel (null) results,
 * sidecar errors and a missing bridge.
 */
import { describe, it, expect, vi } from "vitest";
import {
  requireBridge,
  hasElectronBridge,
  setHasOpenFile,
} from "@/services/bridge/core";
import {
  showOpenDialog,
  pathExists,
  getSamplePath,
  closeWindow,
  minimizeWindow,
  toggleMaximizeWindow,
  onSidecarRestarted,
} from "@/services/bridge/windowLifecycle";
import {
  getContextMenuItems,
  exportEvidenceBundle,
  captureScreenshot,
} from "@/services/bridge/evidenceExport";
import { saveTextFile } from "@/services/bridge/fileExport";
import {
  installBridge,
  resetBridgeAfterEach,
  sidecarError,
} from "@/test/fakeBridge";

resetBridgeAfterEach();

describe("core", () => {
  it("requireBridge throws a clear error without a bridge, returns it with one", () => {
    expect(() => requireBridge()).toThrow(/window\.bitvue is unavailable/);
    expect(hasElectronBridge()).toBe(false);
    const b = installBridge({});
    expect(requireBridge()).toBe(b);
    expect(hasElectronBridge()).toBe(true);
  });

  it("setHasOpenFile writes the quit-confirmation flag both ways", () => {
    setHasOpenFile(true);
    expect(window.__BITVUE_HAS_OPEN_FILE__).toBe(true);
    setHasOpenFile(false);
    expect(window.__BITVUE_HAS_OPEN_FILE__).toBe(false);
  });
});

type Bridge = NonNullable<Window["bitvue"]>;

const CALLS: Array<[keyof Bridge, () => Promise<unknown>, unknown[]]> = [
  ["showOpenDialog", () => showOpenDialog(), [undefined]],
  [
    "showOpenDialog",
    () => showOpenDialog([{ name: "IVF", extensions: [] }]),
    [[{ name: "IVF", extensions: [] }]],
  ],
  ["pathExists", () => pathExists(""), [""]],
  ["getSamplePath", () => getSamplePath("a b.ivf"), ["a b.ivf"]],
  ["closeWindow", () => closeWindow(), []],
  ["minimizeWindow", () => minimizeWindow(), []],
  ["toggleMaximizeWindow", () => toggleMaximizeWindow(), []],
  ["exportEvidenceBundle", () => exportEvidenceBundle({}), [{}]],
  ["captureScreenshot", () => captureScreenshot(), []],
  [
    "saveTextFile",
    () =>
      saveTextFile({
        defaultName: "",
        filterName: "CSV",
        extensions: ["csv"],
        content: "",
      }),
    [{ defaultName: "", filterName: "CSV", extensions: ["csv"], content: "" }],
  ],
];

describe("pass-through calls", () => {
  it.each(CALLS)(
    "%s forwards its arguments and a null (cancelled) result",
    async (method, call, args) => {
      const m = vi.fn().mockResolvedValue(null);
      installBridge({ [method]: m });
      expect(await call()).toBeNull();
      expect(m.mock.calls[0]).toEqual(args);
    },
  );

  it.each(CALLS)("%s rejects with the bridge's error", async (method, call) => {
    const e = sidecarError("IO", "disk full");
    installBridge({ [method]: vi.fn().mockRejectedValue(e) });
    await expect(call()).rejects.toBe(e);
  });

  it.each(CALLS)("%s rejects without a bridge", async (_m, call) => {
    await expect(call()).rejects.toThrow(/window\.bitvue is unavailable/);
  });
});

describe("getContextMenuItems", () => {
  it("unwraps items, including an empty list", async () => {
    const m = vi.fn().mockResolvedValue({ items: [] });
    installBridge({ getContextMenuItems: m });
    expect(await getContextMenuItems("HexView", false, true)).toEqual([]);
    expect(m).toHaveBeenCalledWith("HexView", false, true);
  });

  it("rejects with the sidecar's error and without a bridge", async () => {
    await expect(getContextMenuItems("Player", true, true)).rejects.toThrow(
      /unavailable/,
    );
    const e = sidecarError("BAD_SCOPE", "x");
    installBridge({ getContextMenuItems: vi.fn().mockRejectedValue(e) });
    await expect(getContextMenuItems("Player", true, true)).rejects.toBe(e);
  });
});

describe("onSidecarRestarted", () => {
  it("registers the callback and returns the bridge's unsubscribe", () => {
    const unsubscribe = vi.fn();
    const m = vi.fn().mockReturnValue(unsubscribe);
    installBridge({ onSidecarRestarted: m });
    const cb = vi.fn();
    expect(onSidecarRestarted(cb)).toBe(unsubscribe);
    expect(m).toHaveBeenCalledWith(cb);
  });

  it("throws synchronously without a bridge (it is not async)", () => {
    expect(() => onSidecarRestarted(() => {})).toThrow(/unavailable/);
  });
});
