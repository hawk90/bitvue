/**
 * CSS variable lint (#713): every `var(--x)` without a fallback must name a variable some
 * stylesheet (or inline style) defines. An undefined one makes the whole declaration invalid at
 * computed-value time, so the property silently falls back to inherit/initial: the A/B compare
 * header lost its divider, and `C:` badges went white / error badges transparent (#700).
 *
 * Undefined variables used WITH a fallback still work but can drift from the theme (#611): they
 * are frozen in KNOWN_FALLBACK_ONLY so the list can only shrink.
 */
import { describe, it, expect } from "vitest";
import { readSources, stripCssComments } from "../../test/cssSources";

/** Undefined variables that are only ever used with a fallback (2026-12-13). Remove entries as
 *  they get replaced by theme tokens; never add one. */
const KNOWN_FALLBACK_ONLY = [
  "--accent-color",
  "--accent-hover",
  "--bg-collapse-hover-top",
  "--bg-collapse-top",
  "--bitvue-text-disabled",
  "--bitvue-text-primary",
  "--border-color",
  "--btn-bg",
  "--btn-hover",
  "--btn-hover-bg",
  "--input-bg",
  "--panel-bg",
  "--tooltip-bg",
  "--vscode-badge-background",
  "--vscode-badge-foreground",
  "--vscode-button-background",
  "--vscode-button-border",
  "--vscode-button-foreground",
  "--vscode-button-hoverBackground",
  "--vscode-button-secondaryBackground",
  "--vscode-button-secondaryForeground",
  "--vscode-button-secondaryHoverBackground",
  "--vscode-editor-background",
  "--vscode-focusBorder",
];

const NAME = String.raw`--[A-Za-z0-9_-]+`;

interface VarUse {
  name: string;
  file: string;
  hasFallback: boolean;
}

/** `--x:` declarations in CSS, and `"--x":` style keys / `setProperty("--x", ...)` in TS. */
function collectDefinitions(
  files: { path: string; text: string }[],
): Set<string> {
  const defs = new Set<string>();
  for (const { path, text } of files) {
    const src = path.endsWith(".css") ? stripCssComments(text) : text;
    const patterns = path.endsWith(".css")
      ? [new RegExp(`(${NAME})\\s*:`, "g")]
      : [
          new RegExp(`["'\`](${NAME})["'\`]\\s*:`, "g"),
          new RegExp(`setProperty\\(\\s*["'\`](${NAME})["'\`]`, "g"),
        ];
    for (const re of patterns) {
      for (const m of src.matchAll(re)) defs.add(m[1]);
    }
  }
  return defs;
}

/** Every `var(--x)` / `var(--x, fallback)` with a literal name (template-built names skipped). */
function collectUses(files: { path: string; text: string }[]): VarUse[] {
  const uses: VarUse[] = [];
  const re = new RegExp(`var\\(\\s*(${NAME})\\s*([,)])`, "g");
  for (const { path, text } of files) {
    const src = path.endsWith(".css") ? stripCssComments(text) : text;
    for (const m of src.matchAll(re)) {
      uses.push({ name: m[1], file: path, hasFallback: m[2] === "," });
    }
  }
  return uses;
}

function undefinedWithoutFallback(
  files: { path: string; text: string }[],
): string[] {
  const defs = collectDefinitions(files);
  return collectUses(files)
    .filter((u) => !u.hasFallback && !defs.has(u.name))
    .map((u) => `${u.file}: ${u.name}`);
}

const sources = readSources([".css", ".ts", ".tsx"]);

describe("collectDefinitions / collectUses (the lint itself)", () => {
  const files = [
    {
      path: "a.css",
      text: ":root { --ok: 1px; } /* --commented: 1; */ .x { margin: var(--ok); }",
    },
    {
      path: "b.css",
      text: ".y { color: var(--missing); border: var( --spaced ); background: var(--fb, red); }",
    },
    {
      path: "c.tsx",
      text: 'el.style.setProperty("--set", "1"); const s = { "--key": 2 }; const t = `var(--tpl-${k})`; const u = "var(--set)";',
    },
  ];

  it("collects CSS declarations, style keys and setProperty, not comments", () => {
    const defs = collectDefinitions(files);
    expect([...defs].sort()).toEqual(["--key", "--ok", "--set"]);
  });

  it("collects uses with and without fallback, tolerating spaces; skips template names", () => {
    expect(collectUses(files)).toEqual([
      { name: "--ok", file: "a.css", hasFallback: false },
      { name: "--missing", file: "b.css", hasFallback: false },
      { name: "--spaced", file: "b.css", hasFallback: false },
      { name: "--fb", file: "b.css", hasFallback: true },
      { name: "--set", file: "c.tsx", hasFallback: false },
    ]);
  });

  it("reports exactly the undefined uses without fallback", () => {
    expect(undefinedWithoutFallback(files)).toEqual([
      "b.css: --missing",
      "b.css: --spaced",
    ]);
  });

  it("a commented-out definition does not count", () => {
    expect(
      undefinedWithoutFallback([
        {
          path: "d.css",
          text: "/* :root { --gone: 1; } */ .z { top: var(--gone); }",
        },
      ]),
    ).toEqual(["d.css: --gone"]);
  });
});

describe("frontend CSS variables (#713)", () => {
  it("scans the real sources (not an empty set)", () => {
    const paths = sources.map((s) => s.path);
    expect(paths).toContain("theme/colors.css");
    expect(paths).toContain("components/CompareWorkspace/CompareWorkspace.css");
    expect(collectUses(sources).length).toBeGreaterThan(1000);
  });

  it("uses no undefined variable without a fallback", () => {
    expect(undefinedWithoutFallback(sources)).toEqual([]);
  });

  it("adds no new undefined variable behind a fallback", () => {
    const defs = collectDefinitions(sources);
    const fallbackOnly = [
      ...new Set(
        collectUses(sources)
          .filter((u) => !defs.has(u.name))
          .map((u) => u.name),
      ),
    ].sort();
    const added = fallbackOnly.filter((n) => !KNOWN_FALLBACK_ONLY.includes(n));
    expect(added).toEqual([]);
  });

  it("keeps KNOWN_FALLBACK_ONLY current (drop entries that got fixed)", () => {
    const defs = collectDefinitions(sources);
    const used = new Set(collectUses(sources).map((u) => u.name));
    const stale = KNOWN_FALLBACK_ONLY.filter(
      (n) => defs.has(n) || !used.has(n),
    );
    expect(stale).toEqual([]);
  });
});
