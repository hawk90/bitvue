/**
 * The main `BrowserWindow`: its options (`BITVUE_ELECTRON_WINDOW_SIZE`, `BITVUE_ELECTRON_OFFSCREEN`),
 * renderer console forwarding, the quit-guard close hook, the external-link handler and where the
 * renderer is loaded from. Split out of `main.ts` (#647).
 */

import { BrowserWindow, shell } from "electron";
import { existsSync } from "node:fs";
import path from "node:path";

import { setMainWindow, isQuitConfirmed, requestQuit } from "./quitGuard.js";
import { frontendDistIndex, here, repoRoot } from "./paths.js";

/**
 * Error/warning-level renderer console messages, collected by `createWindow`'s `console-message`
 * forwarder below. `runSelfTestAndExit` fails the run if this is non-empty at the end -- found
 * necessary the hard way: macOS's menu system was completely broken (two separate Tauri-leftover
 * calls throwing an unhandled rejection on *every* launch) for the entire session without
 * BITVUE_ELECTRON_SELFTEST ever catching it, because the selftest checked IPC *data* correctness
 * but never looked at whether the renderer logged any errors along the way. A real bug report
 * ("영상 디코딩도 제대로 안되는구만") is what surfaced it, not this test suite.
 */
export const consoleErrors: string[] = [];

/**
 * Where to load the renderer content from, in priority order:
 * 1. `BITVUE_FRONTEND_URL` (explicit override — e.g. the Vite dev server, `http://localhost:5173`,
 *    for `npm run dev` workflows where `frontend/` is served separately, not built).
 * 2. `frontend/dist/index.html` (dev) or the bundled `resources/frontend/index.html` (packaged),
 *    if it exists — this is the *real* Bitvue Analyzer UI.
 * 3. This package's own placeholder `index.html` — only reached if neither of the above is
 *    available, e.g. a bare `bitvue-desktop` checkout with `frontend/` never built. Logs a
 *    warning so it's not mistaken for the real app.
 */
function resolveRendererTarget(): { kind: "url" | "file"; target: string } {
  const overrideUrl = process.env.BITVUE_FRONTEND_URL;
  if (overrideUrl) return { kind: "url", target: overrideUrl };
  if (existsSync(frontendDistIndex))
    return { kind: "file", target: frontendDistIndex };
  console.warn(
    `[bitvue-desktop] frontend dist not found (${frontendDistIndex}) and BITVUE_FRONTEND_URL not set — ` +
      "loading the placeholder shell instead of the real Bitvue Analyzer UI. " +
      "Run `cd frontend && npm run build`, or set BITVUE_FRONTEND_URL to a dev server.",
  );
  return { kind: "file", target: path.join(here, "index.html") };
}

export function createWindow(): BrowserWindow {
  // BITVUE_ELECTRON_WINDOW_SIZE=<width>x<height> (optional, screenshot/selftest only): overrides
  // the default 1280x800 launch size, e.g. to screenshot-verify the app at its own documented
  // hard floor (minWidth/minHeight below) instead of only ever at the roomy default.
  const sizeOverride = process.env.BITVUE_ELECTRON_WINDOW_SIZE;
  const [overrideWidth, overrideHeight] = sizeOverride
    ? sizeOverride.split("x").map((n) => parseInt(n, 10))
    : [undefined, undefined];

  const win = new BrowserWindow({
    width: overrideWidth || 1280,
    height: overrideHeight || 800,
    title: "Bitvue",
    // Use the same Bitvue mark during `npm run electron` development launches. Packaged builds
    // use the electron-builder icon configured in bitvue-desktop/package.json.
    icon: path.join(repoRoot, "resources", "bitvue-icon.png"),
    // A hard floor instead of letting the window (and WelcomeScreen's now-removed `@media`
    // breakpoints) fight to stay responsive all the way down to near-zero width -- the main
    // analyzer layout (pinned stream tree + inspectors + bottom panels) doesn't hold together
    // below this anyway, so there's nothing to gain from allowing it. Matches the common desktop-
    // app pattern (VS Code does the same) of a minimum window size rather than infinite reflow.
    minWidth: 900,
    minHeight: 600,
    show: process.env.BITVUE_ELECTRON_OFFSCREEN !== "1",
    // Matches the app's dark theme instead of flashing white before the renderer paints.
    backgroundColor: "#2d2d30",
    // macOS only: floats the native traffic lights over App.tsx's `.mac-titlebar-spacer` (colored
    // to match the status bar) instead of drawing Electron's own separate, unstyled white title
    // bar above the app content. Windows/Linux use the custom `TitleBar.tsx` component instead
    // (see `shouldShowTitleBar`) and are unaffected by this.
    titleBarStyle: process.platform === "darwin" ? "hiddenInset" : undefined,
    webPreferences: {
      preload: path.join(here, "preload.cjs"),
      contextIsolation: true,
      nodeIntegration: false,
      // preload.cjs only requires "electron" (contextBridge/ipcRenderer), which a sandboxed
      // preload may use; keep it free of fs/path/other Node modules.
      sandbox: true,
      offscreen: process.env.BITVUE_ELECTRON_OFFSCREEN === "1",
    },
  });
  // Renderer console/load errors don't surface in this process's stdout by default -- a blank
  // page (e.g. a JS asset 404 under file://, an uncaught exception during React mount) is
  // otherwise silent here. Forward them so `npm run electron`'s terminal output is actually
  // useful for debugging instead of just showing an unexplained blank window.
  win.webContents.on(
    "console-message",
    (_event, level, message, line, sourceId) => {
      console.log(`[renderer console] ${sourceId}:${line} ${message}`);
      // level: 0=verbose, 1=info, 2=warning, 3=error (Electron's MessageDetails.level) -- only
      // error-level fails the selftest; warnings are noisy but not indicative of a real bug the
      // way an uncaught exception or unhandled rejection is. (Used to also catch Electron's own
      // "Insecure Content-Security-Policy" warning here pre-SEC-011 fix -- contentSecurityPolicy()
      // (contentSecurityPolicy.ts) means that warning shouldn't fire anymore.)
      if (level >= 3) {
        consoleErrors.push(`${sourceId}:${line} ${message}`);
      }
    },
  );
  win.webContents.on(
    "did-fail-load",
    (_event, errorCode, errorDescription, validatedURL) => {
      console.error(
        `[bitvue-desktop] renderer failed to load ${validatedURL}: ${errorDescription} (${errorCode})`,
      );
    },
  );

  // The OS-native window-chrome close button (the red traffic light on macOS, the
  // title-bar X on Windows/Linux) fires this event directly -- it never goes through
  // `bitvue:closeWindow`'s IPC path at all, so without this listener it bypassed
  // requestQuit()'s confirmation entirely. Prevent the default close and route through the same
  // choke point every other quit trigger uses; once requestQuit() actually confirms, it calls
  // app.quit() itself, which re-fires this same 'close' event with quitConfirmed already true,
  // letting it through for real (no infinite loop).
  win.on("close", (event) => {
    if (isQuitConfirmed()) return;
    event.preventDefault();
    void requestQuit();
  });

  // Without this, Electron's default handling of target="_blank"/window.open() (e.g. WelcomeScreen's
  // GitHub footer link) opens the URL in a brand-new in-app Chromium window rendering the external
  // page INSIDE Bitvue, not the user's actual default browser -- confusing (looks like part of the
  // app broke) and a real security surface (arbitrary external content would run under Bitvue's own
  // window, unconstrained by anything this app controls). Hand every such request off to the OS's
  // real browser instead and deny Electron's own window creation.
  win.webContents.setWindowOpenHandler(({ url }) => {
    void shell.openExternal(url);
    return { action: "deny" };
  });

  setMainWindow(win);

  const renderer = resolveRendererTarget();
  console.log(
    `[bitvue-desktop] loading renderer (${renderer.kind}): ${renderer.target}`,
  );
  if (renderer.kind === "url") {
    win.loadURL(renderer.target);
  } else {
    win.loadFile(renderer.target);
  }
  return win;
}
