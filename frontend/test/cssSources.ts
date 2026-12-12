/**
 * Reads the frontend's own style sources for stylesheet lint tests: every `.css`, `.ts` and
 * `.tsx` file outside node_modules, build output and tests. Hidden files and directories are
 * skipped too: they are tool output, not sources (the gitignored `.design-sync-dist.css` bundle
 * holds a copy of every stylesheet and made each guard fail on a checkout that had it).
 * Paths are relative to `frontend/`.
 */
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative, resolve } from "node:path";

export const FRONTEND_ROOT = resolve(__dirname, "..");

const SKIPPED_DIRS = new Set([
  "node_modules",
  "dist",
  "coverage",
  "tests",
  "test",
  "public",
]);

export interface SourceFile {
  path: string;
  text: string;
}

export function readSources(extensions: readonly string[]): SourceFile[] {
  const out: SourceFile[] = [];
  const walk = (dir: string) => {
    for (const name of readdirSync(dir).sort()) {
      const full = join(dir, name);
      if (name.startsWith(".")) continue;
      if (statSync(full).isDirectory()) {
        if (!SKIPPED_DIRS.has(name)) walk(full);
      } else if (
        extensions.some((ext) => name.endsWith(ext)) &&
        !/\.(test|spec)\.tsx?$/.test(name)
      ) {
        out.push({
          path: relative(FRONTEND_ROOT, full),
          text: readFileSync(full, "utf8"),
        });
      }
    }
  };
  walk(FRONTEND_ROOT);
  return out;
}

/** CSS text with `/* ... *\/` comments removed (so commented-out rules are not counted). */
export function stripCssComments(css: string): string {
  return css.replace(/\/\*[\s\S]*?\*\//g, "");
}
