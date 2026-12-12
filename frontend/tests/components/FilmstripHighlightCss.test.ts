/**
 * Filmstrip selection / reference highlights are drawn with a solid ring only (#946): no blurred
 * box-shadow (glow) and no animation. The rule set comes from ThumbnailsView.css.
 */
import { describe, it, expect } from "vitest";
import { readSources, stripCssComments } from "../../test/cssSources";

const css = stripCssComments(
  readSources([".css"]).find(
    (f) => f.path === "components/Filmstrip/views/ThumbnailsView.css",
  )?.text ?? "",
);

function rulesMatching(pattern: RegExp): { selector: string; body: string }[] {
  const out: { selector: string; body: string }[] = [];
  for (const m of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    if (pattern.test(m[1])) out.push({ selector: m[1].trim(), body: m[2] });
  }
  return out;
}

/** True when any shadow in a `box-shadow` list has a non-zero blur radius (3rd length). */
function hasBlurredShadow(body: string): boolean {
  const decl = /box-shadow\s*:\s*([^;]+);/.exec(body);
  if (!decl) return false;
  return decl[1].split(/,(?![^(]*\))/).some((shadow) => {
    const lengths =
      shadow
        .replace(/[\w-]+\([^)]*\)|#[0-9a-f]+/gi, "")
        .match(/-?\d*\.?\d+[a-z]*/g) ?? [];
    const blur = lengths[2];
    return blur !== undefined && parseFloat(blur) !== 0;
  });
}

describe("filmstrip highlight CSS (#946)", () => {
  it("reads ThumbnailsView.css", () => {
    expect(css.length).toBeGreaterThan(1000);
  });

  it.each([
    [".is-referenced", /\.is-referenced/],
    [".selected", /\.filmstrip-frame\.selected/],
    [".frame-ref-badge", /\.frame-ref-badge/],
  ])("%s rules have no glow and no animation", (_name, pattern) => {
    const rules = rulesMatching(pattern);
    expect(rules.length).toBeGreaterThan(0);
    for (const r of rules) {
      expect(hasBlurredShadow(r.body), r.selector).toBe(false);
      expect(r.body, r.selector).not.toMatch(/animation\s*:/);
    }
  });

  it("the referenced card still has a visible ring", () => {
    const [rule] = rulesMatching(/\.is-referenced \.frame-thumbnail-wrapper/);
    expect(rule.body).toMatch(/box-shadow:\s*0 0 0 2px/);
  });

  it("defines no pulse keyframes", () => {
    expect(css).not.toMatch(/@keyframes\s+(pulse|referencedPulse)\b/);
  });

  it("the blur detector itself flags a glow and passes a ring", () => {
    expect(hasBlurredShadow("box-shadow: 0 0 12px rgb(255 165 0 / 40%);")).toBe(
      true,
    );
    expect(
      hasBlurredShadow("box-shadow: 0 0 0 2px rgb(255 165 0), 0 0 8px #fff;"),
    ).toBe(true);
    expect(hasBlurredShadow("box-shadow: 0 0 0 3px #fff;")).toBe(false);
    expect(hasBlurredShadow("box-shadow: rgb(1 2 3) 0 0 6px;")).toBe(true);
    expect(hasBlurredShadow("box-shadow: 0 0 0 1px #1f7ad9;")).toBe(false);
    expect(hasBlurredShadow("color: red;")).toBe(false);
  });
});
