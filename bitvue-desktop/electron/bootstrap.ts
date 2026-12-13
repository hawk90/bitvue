/**
 * Start-up sequence run once `app.whenReady()` resolves: sidecar process, CSP, IPC handlers, the
 * main window and native menu, then the test mode (`BITVUE_ELECTRON_SELFTEST=1` or
 * `BITVUE_ELECTRON_SCREENSHOT=<png>`) if one is set. Owns the single `SidecarClient`. Split out of
 * `main.ts` (#647); the app-level wiring (name, test-mode userData, single-instance lock, quit
 * events) stays in `main.ts`.
 */

import { app } from "electron";
import { existsSync } from "node:fs";
import path from "node:path";

import { SidecarClient } from "../src/sidecarClient.js";
import { installNativeMacMenu } from "./nativeMenu.js";
import { registerStreamIpcHandlers } from "./ipc/stream.js";
import { registerFrameDecodeIpcHandlers } from "./ipc/frameDecode.js";
import { registerFrameAnalysisIpcHandlers } from "./ipc/frameAnalysis.js";
import { registerSyntaxHexIpcHandlers } from "./ipc/syntaxHex.js";
import { registerCompareDiffIpcHandlers } from "./ipc/compareDiff.js";
import { registerEvidenceExportIpcHandlers } from "./ipc/evidenceExport.js";
import { registerFileExportIpcHandlers } from "./ipc/fileExport.js";
import { registerWindowLifecycleIpcHandlers } from "./ipc/windowLifecycle.js";
import { installContentSecurityPolicy } from "./contentSecurityPolicy.js";
import { consoleErrors, createWindow } from "./mainWindow.js";
import { repoRoot, samplesDir, sidecarBinaryPath } from "./paths.js";
import { runScreenshotAndExit } from "./screenshot.js";
import { runSelfTestAndExit } from "./selfTest.js";

let sidecar: SidecarClient | undefined;
let shuttingDown = false;

function requireSidecar(): SidecarClient {
  if (!sidecar)
    throw new Error(
      "sidecar not started yet — this shouldn't happen post-app.whenReady()",
    );
  return sidecar;
}

/**
 * Registers every `bitvue:*` IPC channel `preload.cjs` exposes as `window.bitvue.*`. Split by
 * feature domain (2026-08-20 axis-1 cleanup -- this used to be one 460-line function mixing
 * every domain together) into `./ipc/*.ts`, mirroring `frontend/services/bridge/*.ts`'s split
 * channel-for-channel so the two sides of the wire read the same way. Each domain module gets
 * `requireSidecar` passed in rather than importing `sidecar` directly, since that module-level
 * variable is only assigned once the sidecar process has actually started (see `main()` below).
 */
function registerIpcHandlers(): void {
  registerStreamIpcHandlers(requireSidecar);
  registerFrameDecodeIpcHandlers(requireSidecar);
  registerFrameAnalysisIpcHandlers(requireSidecar);
  registerSyntaxHexIpcHandlers(requireSidecar);
  registerCompareDiffIpcHandlers(requireSidecar);
  registerEvidenceExportIpcHandlers(requireSidecar);
  registerFileExportIpcHandlers();
  registerWindowLifecycleIpcHandlers(samplesDir);
}

/**
 * Called by `main.ts`'s `window-all-closed` handler: the sidecar's exit is expected from here on,
 * so its `exit` listener stops reporting it, then the process is closed.
 */
export function shutdownSidecar(): void {
  shuttingDown = true;
  sidecar?.close();
}

/** Called by `main.ts`'s `before-quit` handler once the quit is confirmed. */
export function markShuttingDown(): void {
  shuttingDown = true;
}

export async function main(): Promise<void> {
  // macOS dock icon in dev mode -- `npx electron .`/`npm run electron` run the *generic*
  // Electron.app binary from node_modules (that's just what an unpackaged dev launch is), so the
  // dock shows Electron's own default icon regardless of main.ts's app.setName(), unless explicitly
  // overridden here. Packaged builds don't need this: electron-builder bakes the real icon
  // (`build.icon` in package.json) into the .app bundle's Info.plist at build time.
  if (!app.isPackaged && process.platform === "darwin") {
    // resources/bitvue-icon.png is the tracked source of the mark (also the packaged build.icon);
    // bitvue-desktop/build/ is gitignored, so a fresh checkout had no icon there and startup threw.
    app.dock?.setIcon(path.join(repoRoot, "resources", "bitvue-icon.png"));
  }

  if (!existsSync(sidecarBinaryPath)) {
    throw new Error(
      `bitvue-sidecar binary not found at ${sidecarBinaryPath}.\n` +
        `Build it first: cargo build -p bitvue-sidecar (from the repo root).\n` +
        `Or point BITVUE_SIDECAR_BIN at an already-built binary.`,
    );
  }

  // See sidecarClient.ts's module doc: this restarts the *process* on an unexpected crash, not
  // bitvue_engine::Core's in-memory state (no open streams/selection survive a crash — there's
  // nothing to replay them from). The renderer is told via 'bitvue:sidecar-restarted' below so
  // real UI can react (e.g. prompt the user to re-open their file); this shell doesn't do that
  // itself yet since there's no real UI to prompt.
  sidecar = new SidecarClient(sidecarBinaryPath, {
    restart: { maxAttempts: 3, backoffMs: 500 },
  });
  sidecar.on("exit", (code, signal) => {
    if (shuttingDown) return; // expected — we called sidecar.close() ourselves
    console.error(
      `[bitvue-desktop] sidecar exited unexpectedly (code=${code} signal=${signal})`,
    );
  });
  sidecar.on("restart_failed", (attempts: number) => {
    console.error(
      `[bitvue-desktop] sidecar would not stay up after ${attempts} restart attempt(s), giving up`,
    );
  });

  const hello = await sidecar.hello("bitvue-desktop/0.0.1");
  console.log(
    `[bitvue-desktop] sidecar handshake ok, protocol_version=${hello.protocol_version}, pid=${sidecar.pid}`,
  );

  // See contentSecurityPolicy.ts -- must be registered before createWindow()'s
  // loadFile/loadURL call so the very first document response already carries the header.
  installContentSecurityPolicy();

  registerIpcHandlers();
  const win = createWindow();
  installNativeMacMenu(win);

  sidecar.on("restarted", (attempt: number) => {
    console.log(
      `[bitvue-desktop] sidecar restarted (attempt ${attempt}) — application state was lost`,
    );
    win.webContents.send("bitvue:sidecar-restarted");
  });

  if (process.env.BITVUE_ELECTRON_SELFTEST === "1") {
    win.webContents.once("did-finish-load", () => {
      runSelfTestAndExit(win, consoleErrors);
    });
  }

  if (process.env.BITVUE_ELECTRON_SCREENSHOT) {
    win.webContents.once("did-finish-load", () => {
      runScreenshotAndExit(
        win,
        process.env.BITVUE_ELECTRON_SCREENSHOT as string,
        consoleErrors,
      );
    });
  }
}
