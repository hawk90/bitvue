/**
 * Frame-type colors in CSS have one source (#611): the `--frame-<kind>*` tokens of
 * theme/colors.css, mapped to `--frame-color*` by the kind classes there. Plain global CSS means a
 * second `.frame-type-i` or bare `.frame-i` rule anywhere repaints every element with that class,
 * and the winner depends on bundle order.
 */
import { describe, it, expect } from "vitest";
import { readSources, stripCssComments } from "../../test/cssSources";

const KINDS = ["i", "p", "b", "switch", "unknown"] as const;

const cssFiles = readSources([".css"]).map((f) => ({
  ...f,
  text: stripCssComments(f.text),
}));

function rules(css: string): { selectors: string[]; body: string }[] {
  const out: { selectors: string[]; body: string }[] = [];
  for (const m of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    out.push({
      selectors: m[1]
        .split(",")
        .map((s) => s.trim())
        .filter(Boolean),
      body: m[2],
    });
  }
  return out;
}

function file(path: string): string {
  const found = cssFiles.find((f) => f.path === path);
  if (!found) throw new Error(`${path} not found`);
  return found.text;
}

/** `--name: value;` declarations inside the first block whose selector is `selector`. */
function block(css: string, selector: string): Map<string, string> {
  const start = css.indexOf(`${selector} {`);
  expect(start, selector).toBeGreaterThanOrEqual(0);
  const body = css.slice(start, css.indexOf("}", start));
  const vars = new Map<string, string>();
  for (const m of body.matchAll(/(--[\w-]+)\s*:\s*([^;]+);/g)) {
    vars.set(m[1], m[2].trim());
  }
  return vars;
}

function hexToRgb(hex: string): [number, number, number] {
  let h = hex.replace("#", "");
  if (h.length === 3) h = [...h].map((c) => c + c).join("");
  return [0, 2, 4].map((i) => parseInt(h.slice(i, i + 2), 16)) as [
    number,
    number,
    number,
  ];
}

function rgbOf(value: string): [number, number, number] | null {
  const m = /^rgb\((\d+)\s+(\d+)\s+(\d+)\s*\//.exec(value);
  return m ? [Number(m[1]), Number(m[2]), Number(m[3])] : null;
}

describe("frame-type CSS has one source (#611)", () => {
  it("finds the style sources (the walker is not silently empty)", () => {
    expect(cssFiles.length).toBeGreaterThan(50);
    expect(cssFiles.map((f) => f.path)).toContain("theme/colors.css");
  });

  it("defines `.frame-type-<kind>` rules only in FrameTypeBadge.css and the theme mapping", () => {
    const owners = new Set<string>();
    for (const f of cssFiles) {
      for (const r of rules(f.text)) {
        if (
          r.selectors.some((s) =>
            /\.frame-type-(i|p|b|switch|unknown|key|inter|intra)(?![\w-])/.test(
              s,
            ),
          )
        ) {
          owners.add(f.path);
        }
      }
    }
    expect([...owners].sort()).toEqual([
      "components/common/FrameTypeBadge.css",
      "theme/colors.css",
    ]);
  });

  it("has no bare `.frame-<kind>` rule outside theme/colors.css", () => {
    const bare: string[] = [];
    for (const f of cssFiles) {
      if (f.path === "theme/colors.css") continue;
      for (const r of rules(f.text)) {
        for (const s of r.selectors) {
          if (/^\.frame-(i|p|b|switch|unknown|key|inter|intra)$/.test(s)) {
            bare.push(`${f.path}: ${s}`);
          }
        }
      }
    }
    expect(bare).toEqual([]);
  });

  it("uses no undefined `--frame-*-color` variables (old filmstrip names)", () => {
    const hits = cssFiles.filter((f) =>
      /var\(--frame-(i|p|b|keyframe)-color\b/.test(f.text),
    );
    expect(hits.map((f) => f.path)).toEqual([]);
  });

  it("badge colors come from the kind variables, not literals", () => {
    const badge = rules(file("components/common/FrameTypeBadge.css")).find(
      (r) => r.selectors.includes(".frame-type-i"),
    );
    expect(badge?.selectors.sort()).toEqual(
      KINDS.map((k) => `.frame-type-${k}`).sort(),
    );
    expect(badge?.body).toMatch(/background:\s*var\(--frame-color-bg\)/);
    expect(badge?.body).toMatch(/color:\s*var\(--frame-color\)/);
    expect(badge?.body).toMatch(
      /border:\s*1px solid var\(--frame-color-border\)/,
    );
    expect(badge?.body).not.toMatch(/rgb|#[0-9a-f]{3}/i);
  });

  it.each(KINDS)(
    "the `%s` kind classes set --frame-color, -bg and -border to that kind's tokens",
    (kind) => {
      const mapping = rules(file("theme/colors.css")).find((r) =>
        r.selectors.includes(`.frame-type-${kind}`),
      );
      expect(mapping?.selectors).toEqual(
        expect.arrayContaining([`.frame-${kind}`, `.timeline-bar-${kind}`]),
      );
      expect(mapping?.body).toContain(`--frame-color: var(--frame-${kind});`);
      expect(mapping?.body).toContain(
        `--frame-color-bg: var(--frame-${kind}-bg);`,
      );
      expect(mapping?.body).toContain(
        `--frame-color-border: var(--frame-${kind}-border);`,
      );
    },
  );

  it.each([":root", '[data-theme="light"]'])(
    "%s: every --frame-<kind>-bg/-border has the RGB of --frame-<kind>",
    (selector) => {
      const css = file("theme/colors.css");
      const root = block(css, ":root");
      const theme = block(css, selector);
      let checked = 0;
      for (const kind of KINDS) {
        const base =
          theme.get(`--frame-${kind}`) ?? root.get(`--frame-${kind}`);
        expect(base, `--frame-${kind}`).toMatch(/^#[0-9a-f]{3,6}$/i);
        for (const suffix of ["bg", "border"]) {
          const value = theme.get(`--frame-${kind}-${suffix}`);
          if (value === undefined) continue;
          expect(rgbOf(value), `--frame-${kind}-${suffix}`).toEqual(
            hexToRgb(base!),
          );
          checked++;
        }
      }
      expect(checked).toBeGreaterThanOrEqual(6);
    },
  );

  it("the dark theme defines -bg/-border for every kind", () => {
    const root = block(file("theme/colors.css"), ":root");
    for (const kind of KINDS) {
      expect(root.has(`--frame-${kind}-bg`), kind).toBe(true);
      expect(root.has(`--frame-${kind}-border`), kind).toBe(true);
    }
  });
});
