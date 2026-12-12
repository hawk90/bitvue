/**
 * No gradient fills anywhere in the app's CSS (#970, the gradient half of #961's glow guard): a
 * fill is a solid theme colour. `linear-gradient(...)`, `radial-gradient(...)` and
 * `conic-gradient(...)` are refused in any declaration, including custom properties.
 * `repeating-*-gradient(...)` hard-stop patterns (the thumbnail placeholder's stripes, the HRD
 * buffer legend's dashes) are patterns, not fills, and are allowed only in the files listed
 * below, so a new one is a deliberate choice.
 *
 * Component code is scanned too: an inline `style={{ background: "linear-gradient(...)" }}`, a
 * Tailwind `bg-gradient-*` class or an SVG `<linearGradient>` fill never reaches a stylesheet, and
 * the CDEF legend, DualVideoView's difference map and the welcome logo all had one this guard
 * could not see.
 */
import { describe, it, expect } from "vitest";
import { readSources, stripCssComments } from "../../test/cssSources";

/** Files that may use a `repeating-*-gradient` stripe pattern. */
const STRIPE_PATTERN_FILES = [
  "components/Filmstrip/views/ThumbnailsView.css",
  "components/panels/HRDBufferPanel.css",
];

interface Finding {
  where: string;
  repeating: boolean;
}

/** `file: selector -> prop: value` for every gradient in a stylesheet. */
function gradients(path: string, css: string): Finding[] {
  const out: Finding[] = [];
  for (const rule of stripCssComments(css).matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    for (const decl of rule[2].matchAll(/([\w-]+)\s*:\s*([^;]+);?/g)) {
      const value = decl[2];
      if (!/gradient\s*\(/i.test(value)) continue;
      // Each gradient function in the value: plain ones are fills, repeating ones patterns.
      const fns = [
        ...value.matchAll(/((?:repeating-)?[a-z]+-gradient)\s*\(/gi),
      ];
      for (const fn of fns) {
        out.push({
          where: `${path}: ${rule[1].trim().replace(/\s+/g, " ")} -> ${decl[1]}: ${fn[1]}`,
          repeating: fn[1].toLowerCase().startsWith("repeating-"),
        });
      }
    }
  }
  return out;
}

const sheets = readSources([".css"]);
const all = sheets.flatMap((s) => gradients(s.path, s.text));

describe("no gradient fills in any stylesheet (#970)", () => {
  it("reads every stylesheet, including the files #970 named", () => {
    const paths = sheets.map((s) => s.path);
    expect(paths.length).toBeGreaterThan(50);
    for (const p of [
      "App.css",
      "theme/utilities.css",
      "components/Loading.css",
      "components/EnhancedView.css",
      "components/Filmstrip/views/ThumbnailsView.css",
      "components/Filmstrip/views/BPyramidView.css",
    ]) {
      expect(paths).toContain(p);
    }
  });

  it("has no linear/radial/conic gradient", () => {
    expect(all.filter((f) => !f.repeating).map((f) => f.where)).toEqual([]);
  });

  it("stripe patterns stay in the listed files", () => {
    const files = new Set(
      all.filter((f) => f.repeating).map((f) => f.where.split(":")[0]),
    );
    expect([...files].sort()).toEqual([...STRIPE_PATTERN_FILES].sort());
  });

  it("the detector flags fills, tells patterns apart and ignores comments", () => {
    const found = gradients(
      "x.css",
      `.a { background: linear-gradient(90deg, #000, #fff); }
       .b { background-image: url(x.png), radial-gradient(circle, red, blue) }
       :root { --fade: conic-gradient(red, blue); }
       .c { background: repeating-linear-gradient(45deg, #000 0 2px, #fff 2px 4px); }
       .d { background: var(--bg-hover); }
       /* .e { background: linear-gradient(red, blue); } */`,
    );
    expect(found).toEqual([
      {
        where: "x.css: .a -> background: linear-gradient",
        repeating: false,
      },
      {
        where: "x.css: .b -> background-image: radial-gradient",
        repeating: false,
      },
      { where: "x.css: :root -> --fade: conic-gradient", repeating: false },
      {
        where: "x.css: .c -> background: repeating-linear-gradient",
        repeating: true,
      },
    ]);
  });
});

describe("one .skeleton (#970)", () => {
  it("is defined only in components/Loading.css, as a solid fill", () => {
    const owners = sheets.filter((s) =>
      /(^|[\s,}])\.skeleton\s*\{/.test(stripCssComments(s.text)),
    );
    expect(owners.map((s) => s.path)).toEqual(["components/Loading.css"]);
    const body = /\.skeleton\s*\{([^}]*)\}/.exec(
      stripCssComments(owners[0].text),
    )![1];
    expect(body).toMatch(/background:\s*var\(--[\w-]+\);/);
    expect(body).not.toMatch(/background-(size|position)/);
  });
});

/** `file:line: match` for every gradient in component code (comments ignored). */
function codeGradients(path: string, code: string): string[] {
  // Blank out comments but keep line numbers: block comments (including JSX `{/* */}`) and
  // whole-line `//` comments. A `//` after code is left alone (it may be inside a string or URL).
  const stripped = code
    .replace(/\/\*[\s\S]*?\*\//g, (c) => c.replace(/[^\n]/g, " "))
    .replace(/^\s*\/\/.*$/gm, "");
  const out: string[] = [];
  stripped.split("\n").forEach((line, i) => {
    for (const m of line.matchAll(
      /(?:repeating-)?[a-z]+-gradient\s*\(|\bbg-gradient-[\w-]+|<(?:linear|radial)Gradient\b/gi,
    )) {
      out.push(`${path}:${i + 1}: ${m[0]}`);
    }
  });
  return out;
}

describe("no gradients in component code", () => {
  const code = readSources([".ts", ".tsx"]);

  it("reads the component sources, including the files that had one", () => {
    const paths = code.map((s) => s.path);
    expect(paths.length).toBeGreaterThan(100);
    for (const p of [
      "components/Player/views/AV1FeaturesView.tsx",
      "components/Player/views/DualVideoView.tsx",
      "components/welcome/WelcomeHeader.tsx",
    ]) {
      expect(paths).toContain(p);
    }
  });

  it("has no CSS gradient function, Tailwind gradient class or SVG gradient", () => {
    expect(code.flatMap((s) => codeGradients(s.path, s.text))).toEqual([]);
  });

  it("the detector finds each form and skips comments", () => {
    expect(
      codeGradients(
        "x.tsx",
        [
          `const a = { background: "linear-gradient(to right, red, yellow)" };`,
          `<div className="w-32 bg-gradient-to-r from-blue-500" />`,
          `<radialGradient id="g" />`,
          `// a linear-gradient( in a line comment`,
          `{/* bg-gradient-to-r in a JSX comment */}`,
          `/** a <linearGradient> in a doc comment */`,
          `const ok = "gradient descent"; // the word alone is fine`,
        ].join("\n"),
      ),
    ).toEqual([
      "x.tsx:1: linear-gradient(",
      "x.tsx:2: bg-gradient-to-r",
      "x.tsx:3: <radialGradient",
    ]);
  });
});
