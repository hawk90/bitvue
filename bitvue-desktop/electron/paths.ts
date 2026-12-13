/**
 * Filesystem locations the main process resolves at start-up: the repo checkout (dev) or
 * `process.resourcesPath` (packaged). Split out of `main.ts` (#647); must stay directly under
 * `electron/` because `here`/`repoRoot` are derived from this module's own URL
 * (dist/electron/paths.js).
 */

import { app } from "electron";
import path from "node:path";
import { fileURLToPath } from "node:url";

export const here = path.dirname(fileURLToPath(import.meta.url));
// dist/electron/main.js -> dist/electron -> dist -> bitvue-desktop -> repo root
export const repoRoot = path.resolve(here, "..", "..", "..");
const defaultBinaryName =
  process.platform === "win32" ? "bitvue-sidecar.exe" : "bitvue-sidecar";
/**
 * Packaged builds (`app.isPackaged`) don't have a `target/`/`frontend/` checkout next to the
 * app — electron-builder's `extraResources` (see `bitvue-desktop/package.json`'s `build` field)
 * copies the release sidecar binary and built frontend into `process.resourcesPath` instead
 * (`Contents/Resources` on macOS, `resources/` next to the exe on Windows/Linux). Dev mode keeps
 * resolving against the repo checkout so `npm run electron` works without packaging first.
 */
export const sidecarBinaryPath =
  process.env.BITVUE_SIDECAR_BIN ??
  (app.isPackaged
    ? path.join(process.resourcesPath, "bin", defaultBinaryName)
    : path.join(repoRoot, "target", "debug", defaultBinaryName));

// Packaged builds ship the built frontend under resources/frontend/ (extraResources, see
// sidecarBinaryPath's doc above); dev mode resolves against the repo checkout.
export const frontendDistIndex = app.isPackaged
  ? path.join(process.resourcesPath, "frontend", "index.html")
  : path.join(repoRoot, "frontend", "dist", "index.html");

// Welcome screen's "Samples" quick-open list (frontend/components/welcome/sampleCatalog.ts).
// Packaged builds already bundle the `sample_*` clips of `test_data/` via package.json's
// `build.extraResources` ({from: "../test_data", to: "samples", filter: ["sample_*"]}) -- this just mirrors that same resourcesPath/repoRoot
// split every other path in this file uses. `bitvue:getSamplePath` doesn't check existence
// itself (matches `bitvue:pathExists`'s split responsibility), the renderer already has
// `pathExists` for that -- relevant regardless of packaging, since the catalog currently lists
// several filenames that don't exist as real files yet either way (see sampleCatalog.ts).
export const samplesDir = app.isPackaged
  ? path.join(process.resourcesPath, "samples")
  : path.join(repoRoot, "test_data");
