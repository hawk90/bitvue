/**
 * No glow anywhere in the app's CSS (#961, widening #946's filmstrip-only guard): a highlight is a
 * solid ring (`box-shadow: 0 0 0 Npx`) or border. A glow is a shadow with no offset and a blur
 * radius, in `box-shadow`, `text-shadow` or `filter: drop-shadow(...)`, or in a custom property
 * holding a shadow. Offset drop shadows (elevation, e.g. `--shadow-md`) are not glows.
 */
import { describe, it, expect } from "vitest";
import { readSources, stripCssComments } from "../../test/cssSources";

/** Individual shadows of one declaration value: comma-split outside parentheses, or the
 *  arguments of each `drop-shadow(...)` for `filter`. */
function shadowsOf(prop: string, value: string): string[] {
  if (prop === "filter") {
    return Array.from(
      value.matchAll(/drop-shadow\(([^()]*(?:\([^()]*\))?[^()]*)\)/g),
      (m) => m[1],
    );
  }
  return value.split(/,(?![^(]*\))/);
}

/** True for a zero-offset shadow with a non-zero blur radius. */
function isGlow(shadow: string): boolean {
  const lengths =
    shadow
      .replace(/[\w-]+\([^)]*\)|#[0-9a-f]+|\binset\b/gi, "")
      .match(/-?\d*\.?\d+[a-z%]*/g) ?? [];
  if (lengths.length < 3) return false;
  const [x, y, blur] = lengths.map(parseFloat);
  return x === 0 && y === 0 && blur !== 0;
}

/** `file: selector -> prop: value` for every glow in a stylesheet. */
function glows(path: string, css: string): string[] {
  const out: string[] = [];
  for (const rule of stripCssComments(css).matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    for (const decl of rule[2].matchAll(/([\w-]+)\s*:\s*([^;]+);/g)) {
      const prop = decl[1];
      const shadowLike =
        prop === "box-shadow" ||
        prop === "text-shadow" ||
        prop === "filter" ||
        (prop.startsWith("--") && /shadow|glow/.test(prop));
      if (!shadowLike) continue;
      if (shadowsOf(prop, decl[2]).some(isGlow)) {
        out.push(
          `${path}: ${rule[1].trim().replace(/\s+/g, " ")} -> ${prop}: ${decl[2].trim().replace(/\s+/g, " ")}`,
        );
      }
    }
  }
  return out;
}

const sheets = readSources([".css"]);

describe("no glow in any stylesheet (#961)", () => {
  it("reads every stylesheet, including the two #961 named", () => {
    const paths = sheets.map((s) => s.path);
    expect(paths.length).toBeGreaterThan(50);
    expect(paths).toContain("components/Filmstrip/views/FrameSizesView.css");
    expect(paths).toContain("components/Filmstrip/views/BPyramidView.css");
  });

  it("has no zero-offset blurred shadow", () => {
    expect(sheets.flatMap((s) => glows(s.path, s.text))).toEqual([]);
  });

  it("the detector flags glows and passes rings and drop shadows", () => {
    expect(isGlow("0 0 8px rgb(0 122 204 / 60%)")).toBe(true);
    expect(isGlow(" 0 0 6px var(--accent)")).toBe(true);
    expect(isGlow("rgb(1 2 3) 0 0 3px")).toBe(true);
    expect(isGlow("inset 0 0 4px #fff")).toBe(true);
    expect(isGlow("0 0 0 2px var(--accent)")).toBe(false);
    expect(isGlow("0 4px 12px rgb(0 0 0 / 50%)")).toBe(false);
    expect(isGlow("none")).toBe(false);
    expect(
      glows(
        "x.css",
        `.a { box-shadow: 0 0 0 1px #fff, 0 0 6px #0f0; }
         .b { filter: brightness(1.2) drop-shadow(0 0 4px red); }
         .c { text-shadow: 0 1px 2px #000; }
         :root { --glow-accent: 0 0 10px blue; --shadow-md: 0 4px 8px #000; }
         /* .d { box-shadow: 0 0 9px red; } */`,
      ),
    ).toEqual([
      "x.css: .a -> box-shadow: 0 0 0 1px #fff, 0 0 6px #0f0",
      "x.css: .b -> filter: brightness(1.2) drop-shadow(0 0 4px red)",
      "x.css: :root -> --glow-accent: 0 0 10px blue",
    ]);
  });
});
