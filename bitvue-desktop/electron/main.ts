/**
 * Electron main process entry point. Spawns the `bitvue-sidecar` Rust binary via
 * `SidecarClient` and exposes a small, named set of IPC channels to the renderer (via
 * `electron/preload.cjs`'s `contextBridge`) — deliberately not a generic "invoke any sidecar
 * method" passthrough, matching the "typed, query-shaped IPC" principle from
 * `docs/DEVELOPMENT_PHASES.md` § "제품 아키텍처 확정".
 *
 * This is the last previously-unproven link in the Tauri→Electron bridge: `bitvue-protocol`
 * (wire schema) → `bitvue-sidecar` (Rust process) → `SidecarClient` (Node client, `../src/`)
 * were all verified independently; this file is what actually turns that into a running
 * Electron app that a renderer can talk to.
 *
 * Known simplifications (prototype proving the architecture, not production-hardened):
 *  - No input validation on the IPC handler params beyond what the sidecar itself rejects.
 *  - Single global `SidecarClient` instance, no multi-window/multi-stream-session story yet.
 *
 * This file keeps only the app-level wiring that has to run at import time (app name, test-mode
 * userData isolation, single-instance lock, quit events). The rest lives in (#647):
 *  - `bootstrap.ts`: `main()` start-up sequence after `app.whenReady()`, owns the `SidecarClient`
 *  - `mainWindow.ts`: `createWindow()` (`BITVUE_ELECTRON_WINDOW_SIZE`/`_OFFSCREEN`, link handler)
 *  - `contentSecurityPolicy.ts`, `paths.ts`
 *  - `selfTest.ts`: `BITVUE_ELECTRON_SELFTEST=1` (`runSelfTestAndExit`)
 *  - `screenshot.ts`: `BITVUE_ELECTRON_SCREENSHOT*` hooks (`runScreenshotAndExit`)
 */

import { app, BrowserWindow } from "electron";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";

import { isQuitConfirmed, requestQuit } from "./quitGuard.js";
import { main, markShuttingDown, shutdownSidecar } from "./bootstrap.js";

// Keep Electron's native application identity aligned with the packaged product name. Without
// this, development launches expose the npm package name (`bitvue-desktop`) -- or just
// "Electron" -- in the macOS menu bar/app switcher even though electron-builder is configured
// for `Bitvue`. Must run before app.whenReady(): macOS reads the menu-bar app name at launch, a
// post-ready app.setName() call (where this used to live, inside main()) is too late to change
// what's already been drawn.
app.setName("Bitvue");

// Test/screenshot/selftest runs each need their own isolated profile. Sharing the real user's
// `userData` dir with a concurrently-running dev instance (or with each other, across repeated
// automated runs) lets two processes fight over the same Chromium LevelDB-backed localStorage,
// which silently corrupts/empties it under concurrent access -- found 2026-08-21 via a real
// dev-session collision (running `scripts/dev.sh` and a second `npx electron .` at once): the
// second instance rendered a totally blank welcome screen, and separately the FIRST instance's
// `bitvue-recent-files` localStorage entry was wiped out from under it. Isolating test-mode runs
// to a fresh temp directory also makes them properly reproducible (no dependency on leftover
// state from an unrelated earlier run) -- see `feedback_no_neon_ai_dashboard_look.md`'s
// WelcomeScreen redesign notes for how that leftover-state dependency wasted a long debugging
// detour before this was found to be the real cause.
if (
  process.env.BITVUE_ELECTRON_SCREENSHOT ||
  process.env.BITVUE_ELECTRON_SELFTEST === "1"
) {
  app.setPath(
    "userData",
    mkdtempSync(path.join(tmpdir(), "bitvue-electron-test-")),
  );
}

// Prevents the same corruption/blank-window failure mode for real (non-test) launches too: only
// one real Bitvue instance should ever hold a given userData dir's Chromium profile at a time.
// Standard Electron single-instance pattern -- a second launch attempt just focuses the first
// instance's window instead of starting its own (broken) second copy.
const gotSingleInstanceLock = app.requestSingleInstanceLock();
if (!gotSingleInstanceLock) {
  app.quit();
} else {
  app.on("second-instance", () => {
    const existingWindow = BrowserWindow.getAllWindows()[0];
    if (existingWindow) {
      if (existingWindow.isMinimized()) existingWindow.restore();
      existingWindow.focus();
    }
  });

  app
    .whenReady()
    .then(main)
    .catch((err) => {
      console.error("[bitvue-desktop] fatal startup error:", err);
      app.exit(1);
    });
}

app.on("window-all-closed", () => {
  // Only reached once a window has actually closed for real -- with the quit-guard gate in
  // createWindow()'s 'close' listener (mainWindow.ts), that only happens after requestQuit() has confirmed (or
  // decided confirmation wasn't needed), so this cleanup can't fire while a "Quit Bitvue?" dialog
  // is still pending / could still be cancelled.
  shutdownSidecar();
  if (process.platform !== "darwin") app.quit();
});

// The other half of requestQuit()'s choke point (alongside mainWindow.ts's createWindow()'s
// 'close' listener) -- catches every app.quit() call, including `bitvue:closeWindow`'s IPC
// handler and the native macOS menu's "Quit" item (installNativeMacMenu's `menu-quit` dispatch,
// via App.tsx's closeWindow() -> requestQuit() -> app.quit()). Before this fix, `before-quit`
// closed the sidecar unconditionally and immediately, which -- once requestQuit() could
// legitimately delay or cancel a quit -- would have killed the sidecar out from under a still-
// running app if the user hit Cancel in the confirmation dialog. Now it only ever runs cleanup
// once quitConfirmed is true (i.e. after requestQuit() already decided to actually quit);
// otherwise it defers to requestQuit() the same way the window 'close' listener does.
app.on("before-quit", (event) => {
  if (isQuitConfirmed()) {
    markShuttingDown();
    return;
  }
  event.preventDefault();
  void requestQuit();
});
