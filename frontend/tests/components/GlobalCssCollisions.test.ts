/**
 * Global CSS class / keyframes collisions (#948). Stylesheets are plain global imports, so a bare
 * `.tooltip { ... }` in one file restyles every `.tooltip` element of every component, and a
 * bare `.frame-number` in StreamPlayer.css also hit the filmstrip tooltip's
 * `.filmstrip-tooltip .frame-number`. Same for `@keyframes` names: the last one loaded wins.
 *
 * A class with an unscoped rule (`.x`, `.x:hover`) in file A must not appear in any selector
 * of another file, and must not have unscoped rules in two files. New component rules go under
 * the component's root class. The existing collisions (2026-12-13) are frozen below so the lists
 * can only shrink: remove entries as they get scoped; never add one.
 */
import { describe, it, expect } from "vitest";
import { readSources, stripCssComments } from "../../test/cssSources";

/** Includes the intended global theme mappings of theme/colors.css (frame-<kind>,
 *  frame-type-<kind>, timeline-bar-<kind>), which FrameTypeCss.test.ts guards separately. */
const KNOWN_CLASS_COLLISIONS = [
  "bottom-panel-content",
  "bottom-panel-tab",
  "btn",
  "details-grid",
  "details-label",
  "details-value",
  "empty-state",
  "empty-state-description",
  "empty-state-icon",
  "empty-state-title",
  "error-dialog-content",
  "expand-placeholder",
  "expand-toggle",
  "filmstrip-content",
  "filmstrip-frame",
  "filmstrip-tooltip",
  "filmstrip-view-btn",
  "frame-b",
  "frame-i",
  "frame-p",
  "frame-switch",
  "frame-thumbnail",
  "frame-type-b",
  "frame-type-i",
  "frame-type-p",
  "frame-type-switch",
  "frame-type-unknown",
  "legend-color",
  "legend-item",
  "loading-progress",
  "panel-content",
  "panel-divider",
  "panel-footer",
  "panel-header",
  "panel-title",
  "ref-index",
  "sidebar-tab",
  "skeleton",
  "skeleton-text",
  "spinner",
  "stat-label",
  "stat-value",
  "stats-grid",
  "stats-label",
  "stats-value",
  "status-bar-center",
  "status-bar-left",
  "status-bar-right",
  "status-item",
  "status-shortcuts-btn",
  "tab-icon",
  "timeline",
  "timeline-bar-b",
  "timeline-bar-i",
  "timeline-bar-inter",
  "timeline-bar-key",
  "timeline-bar-p",
  "timeline-bar-switch",
  "timeline-bar-unknown",
  "welcome-row",
  "yuv-canvas",
  "yuv-toolbar",
];

const KNOWN_KEYFRAMES_COLLISIONS = [
  "dialogFadeIn",
  "dropdownFadeIn",
  "fadeIn",
  "pulse",
  "shimmer",
  "slideDown",
  "spin",
];

interface CssFile {
  path: string;
  text: string;
}

const BARE_CLASS = /^\.([A-Za-z_][\w-]*)(::?[\w-]+(\([^)]*\))?)*$/;

/** Classes with an unscoped rule anywhere, mapped to the files that define them. */
function classCollisions(files: CssFile[]): Map<string, string[]> {
  const bare = new Map<string, Set<string>>();
  const used = new Map<string, Set<string>>();
  const add = (m: Map<string, Set<string>>, k: string, f: string) => {
    if (!m.has(k)) m.set(k, new Set());
    m.get(k)!.add(f);
  };
  for (const f of files) {
    const css = stripCssComments(f.text);
    for (const rule of css.matchAll(/([^{}]+)\{[^{}]*\}/g)) {
      for (const sel of rule[1].split(",").map((s) => s.trim())) {
        const m = BARE_CLASS.exec(sel);
        if (m) add(bare, m[1], f.path);
        for (const c of sel.matchAll(/\.([A-Za-z_][\w-]*)/g)) {
          add(used, c[1], f.path);
        }
      }
    }
  }
  const out = new Map<string, string[]>();
  for (const [cls, owners] of bare) {
    const others = [...used.get(cls)!].filter((p) => !owners.has(p));
    if (owners.size > 1 || others.length > 0) {
      out.set(cls, [...owners, ...others].sort());
    }
  }
  return out;
}

function keyframesCollisions(files: CssFile[]): Map<string, string[]> {
  const owners = new Map<string, string[]>();
  for (const f of files) {
    for (const m of stripCssComments(f.text).matchAll(
      /@keyframes\s+([\w-]+)/g,
    )) {
      owners.set(m[1], [...(owners.get(m[1]) ?? []), f.path]);
    }
  }
  return new Map([...owners].filter(([, files]) => files.length > 1));
}

const sources = readSources([".css"]);

describe("classCollisions / keyframesCollisions (the lint itself)", () => {
  const files = [
    {
      path: "a.css",
      text: ".tip { padding: 4px; } .own .num { color: red; } .x:hover { top: 0; } @keyframes spin {}",
    },
    {
      path: "b.css",
      text: ".tip { padding: 6px; } .card .x { color: blue; } /* .num { } */ @keyframes spin-slow {}",
    },
    {
      path: "c.css",
      text: ".root .num { margin: 0; } .solo { top: 0; } .solo::after { content: ''; } @keyframes spin {}",
    },
  ];

  it("flags a bare class defined twice or styled by another file, not scoped-only or same-file reuse", () => {
    expect([...classCollisions(files)].sort()).toEqual([
      ["tip", ["a.css", "b.css"]],
      ["x", ["a.css", "b.css"]],
    ]);
  });

  it("flags a keyframes name defined in two files (exact name)", () => {
    expect([...keyframesCollisions(files)]).toEqual([
      ["spin", ["a.css", "c.css"]],
    ]);
  });
});

describe("frontend global CSS collisions (#948)", () => {
  it("scans the real sources", () => {
    expect(sources.length).toBeGreaterThan(50);
  });

  it(".tooltip and .frame-number are no longer global collisions", () => {
    const c = classCollisions(sources);
    expect(c.has("tooltip")).toBe(false);
    expect(c.has("frame-number")).toBe(false);
    expect(c.has("frame-size")).toBe(false);
  });

  it("adds no new class collision", () => {
    const added = [...classCollisions(sources)]
      .filter(([cls]) => !KNOWN_CLASS_COLLISIONS.includes(cls))
      .map(([cls, files]) => `${cls}: ${files.join(", ")}`);
    expect(added).toEqual([]);
  });

  it("adds no new keyframes collision", () => {
    const added = [...keyframesCollisions(sources)]
      .filter(([name]) => !KNOWN_KEYFRAMES_COLLISIONS.includes(name))
      .map(([name, files]) => `${name}: ${files.join(", ")}`);
    expect(added).toEqual([]);
  });

  it("keeps the known lists current (drop entries that got fixed)", () => {
    const classes = classCollisions(sources);
    const keyframes = keyframesCollisions(sources);
    expect(KNOWN_CLASS_COLLISIONS.filter((c) => !classes.has(c))).toEqual([]);
    expect(KNOWN_KEYFRAMES_COLLISIONS.filter((k) => !keyframes.has(k))).toEqual(
      [],
    );
  });
});
