import { session } from "electron";

/**
 * Content-Security-Policy (SEC-011): no CSP existed anywhere post-Electron-migration -- Tauri's
 * built-in CSP was dropped and never replaced, so Electron prints its own "Electron Security
 * Warning (Insecure Content-Security-Policy)" on every launch. Applied via
 * `session.defaultSession.webRequest.onHeadersReceived` (`installContentSecurityPolicy`, below,
 * called from bootstrap.ts's main()) rather
 * than a `<meta http-equiv="Content-Security-Policy">` tag, because it's the one place that
 * covers every way the renderer's document actually gets loaded: packaged `file://`
 * (win.loadFile against resources/frontend/index.html), the repo-checkout dev flow (also
 * `file://`, same code path, just frontend/dist/index.html -- see mainWindow.ts's `resolveRendererTarget`), and
 * the `BITVUE_FRONTEND_URL` override (a live Vite dev server, win.loadURL). A <meta> tag would
 * have to be duplicated across this package's own placeholder index.html *and* frontend's built
 * dist/index.html (regenerated on every `vite build`, so anything checked into
 * frontend/index.html wouldn't survive into the shipped artifact anyway), and couldn't apply at
 * all to the BITVUE_FRONTEND_URL case since that document's <head> comes from Vite's dev server,
 * not this repo.
 *
 * The renderer never does fetch/XHR to a remote origin -- all real data comes over Electron IPC
 * via `window.bitvue` (see electronBridgeService.ts's module doc) -- and never loads remote
 * images or fonts (codicon.ttf is bundled under frontend/public/fonts; thumbnails/screenshots
 * are `data:` URLs, see e.g. useFilmstripState.ts and captureScreenshot's doc below). So this is
 * a real, restrictive policy, not a rubber-stamped `default-src *`.
 *
 * `style-src` needs 'unsafe-inline': React's `style={{...}}` prop compiles to a DOM `style`
 * attribute, which CSP's style-src covers (not just <style> tags/<link rel=stylesheet>) -- this
 * codebase uses inline styles pervasively (e.g. App.tsx's noFramesError block), so disallowing
 * it would break large parts of the UI, not just an edge case. There's no user-controlled HTML
 * ever injected this way (no dangerouslySetInnerHTML in the tree, verified by grep), so the XSS
 * risk 'unsafe-inline' style normally carries doesn't apply here the way it would for
 * script-src, which stays locked down.
 *
 * `script-src`/`connect-src` are relaxed (`'unsafe-eval'`, `ws:`/`wss:`) only when
 * `BITVUE_FRONTEND_URL` is set -- Vite's dev-server client/HMR runtime needs both (module
 * transform eval, and a WebSocket back to the dev server for live reload). The packaged and
 * default repo-checkout dev flows (both `file://`) never hit this branch, so production and the
 * normal `scripts/dev.sh` flow both get the strict policy.
 */
function contentSecurityPolicy(): string {
  const devServerUrl = process.env.BITVUE_FRONTEND_URL;
  const scriptSrc = devServerUrl ? "'self' 'unsafe-eval'" : "'self'";
  const connectSrc = devServerUrl ? "'self' ws: wss:" : "'self'";
  return [
    "default-src 'self'",
    `script-src ${scriptSrc}`,
    "style-src 'self' 'unsafe-inline'",
    "img-src 'self' data:",
    "font-src 'self' data:",
    `connect-src ${connectSrc}`,
    "object-src 'none'",
    "base-uri 'none'",
    "form-action 'none'",
    "frame-src 'none'",
  ].join("; ");
}

/**
 * Adds `contentSecurityPolicy()` to every response the default session receives. Must run before
 * the window's loadFile/loadURL call so the very first document response already carries it.
 */
export function installContentSecurityPolicy(): void {
  const csp = contentSecurityPolicy();
  session.defaultSession.webRequest.onHeadersReceived((details, callback) => {
    callback({
      responseHeaders: {
        ...details.responseHeaders,
        "Content-Security-Policy": [csp],
      },
    });
  });
}
