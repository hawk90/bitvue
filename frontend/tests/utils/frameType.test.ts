import { describe, it, expect, afterEach } from "vitest";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { resolve as resolvePath } from "node:path";
import {
  FRAME_KINDS,
  FRAME_KIND_FALLBACK_COLORS,
  frameKind,
  frameKindClass,
  frameTypeColor,
  resolveFrameTypeColor,
} from "@/utils/frameType";
import { getFrameTypeColorClass } from "@/types/video";

describe("frameKind", () => {
  it.each([
    ["I", "i"],
    ["i", "i"],
    ["KEY", "i"],
    ["Intra", "i"],
    ["IDR", "i"],
    ["SI", "i"],
    ["IRAP", "i"],
    // H.265 IRAP pictures (the indexer's labels for an IRAP picture of I slices)
    ["BLA", "i"],
    ["CRA", "i"],
    // H.266: a GDR picture that is its own recovery point
    ["GDR", "i"],
    ["P", "p"],
    ["INTER", "p"],
    ["SP", "p"],
    ["P_FRAME", "p"],
    ["B", "b"],
    ["B_REF", "b"],
    ["BFrame", "b"],
    ["b-pyramid", "b"],
    ["SWITCH", "switch"],
    ["SW", "switch"],
    ["IO", "i"],
    ["INTRA_ONLY", "i"],
    // VP9 show_existing_frame: codes nothing, no frame type of its own
    ["SE", "unknown"],
    ["UNKNOWN", "unknown"],
    ["", "unknown"],
    ["Bogus", "unknown"],
  ])("%s -> %s", (input, expected) => {
    expect(frameKind(input)).toBe(expected);
  });

  it("treats a missing type as unknown", () => {
    expect(frameKind(undefined)).toBe("unknown");
    expect(frameKind(null)).toBe("unknown");
  });
});

describe("one mapping for every widget", () => {
  it("gives the same kind to a frame type in every class family", () => {
    for (const type of ["I", "KEY", "INTRA", "P", "INTER", "B", "B_REF", "X"]) {
      const kind = frameKind(type);
      expect(frameKindClass("timeline-bar", type)).toBe(`timeline-bar-${kind}`);
      expect(frameKindClass("frame-type", type)).toBe(`frame-type-${kind}`);
      expect(getFrameTypeColorClass(type)).toBe(`frame-${kind}`);
    }
  });
});

describe("frameTypeColor (one colour source, #707)", () => {
  it.each([
    ["I", "var(--frame-i)"],
    ["key", "var(--frame-i)"],
    [" IO ", "var(--frame-i)"],
    ["P", "var(--frame-p)"],
    ["INTER", "var(--frame-p)"],
    ["B", "var(--frame-b)"],
    ["B_REF", "var(--frame-b)"],
    ["SW", "var(--frame-switch)"],
    ["BLA", "var(--frame-i)"],
    ["CRA", "var(--frame-i)"],
    ["GDR", "var(--frame-i)"],
    ["RASL", "var(--frame-unknown)"],
    ["", "var(--frame-unknown)"],
    [null, "var(--frame-unknown)"],
    [undefined, "var(--frame-unknown)"],
  ])("%j -> %s", (input, expected) => {
    expect(frameTypeColor(input)).toBe(expected);
  });

  it("names a --frame-<kind> variable for every kind, matching frameKindClass", () => {
    for (const kind of FRAME_KINDS) {
      const sample = { i: "I", p: "P", b: "B", switch: "SW", unknown: "?" }[
        kind
      ];
      expect(frameTypeColor(sample)).toBe(`var(--frame-${kind})`);
      expect(frameKindClass("frame", sample)).toBe(`frame-${kind}`);
    }
  });
});

describe("resolveFrameTypeColor (canvas)", () => {
  const root = document.documentElement;
  afterEach(() => {
    for (const kind of FRAME_KINDS)
      root.style.removeProperty(`--frame-${kind}`);
  });

  it("returns the theme value set on the document root", () => {
    root.style.setProperty("--frame-i", "#d13438");
    expect(resolveFrameTypeColor("KEY")).toBe("#d13438");
  });

  it("follows a theme switch without caching", () => {
    root.style.setProperty("--frame-p", "#2da44e");
    expect(resolveFrameTypeColor("P")).toBe("#2da44e");
    root.style.setProperty("--frame-p", "#107c10");
    expect(resolveFrameTypeColor("P")).toBe("#107c10");
  });

  it("falls back to the dark-theme value when the variable is not set", () => {
    for (const kind of FRAME_KINDS) {
      const sample = { i: "I", p: "P", b: "B", switch: "SW", unknown: "" }[
        kind
      ];
      expect(resolveFrameTypeColor(sample)).toBe(
        FRAME_KIND_FALLBACK_COLORS[kind],
      );
    }
  });

  it("never returns a var() string (a canvas would ignore it)", () => {
    for (const t of ["I", "P", "B", "SW", "?", null]) {
      expect(resolveFrameTypeColor(t)).not.toMatch(/var\(/);
    }
  });

  it("treats a whitespace-only value as unset", () => {
    root.style.setProperty("--frame-b", " ");
    expect(resolveFrameTypeColor("B")).toBe(FRAME_KIND_FALLBACK_COLORS.b);
  });
});

describe("FRAME_KIND_FALLBACK_COLORS matches theme/colors.css (differential)", () => {
  it("equals the :root --frame-<kind> declarations", () => {
    const css = readFileSync(
      resolvePath(__dirname, "../../theme/colors.css"),
      "utf8",
    );
    const rootBlock = css.slice(css.indexOf(":root {"), css.indexOf("}"));
    for (const kind of FRAME_KINDS) {
      const m = rootBlock.match(new RegExp(`--frame-${kind}:\\s*([^;]+);`));
      expect(m?.[1].trim(), `--frame-${kind}`).toBe(
        FRAME_KIND_FALLBACK_COLORS[kind],
      );
    }
  });
});

describe("no component keeps its own frame-type colour table (#707)", () => {
  it("finds no `I:`/`KEY:`/`P:`/`B:` -> hex literal outside utils/frameType.ts", () => {
    const frontend = resolvePath(__dirname, "../..");
    const offenders: string[] = [];
    const walk = (dir: string) => {
      for (const name of readdirSync(dir)) {
        if (["node_modules", "dist", "tests", "coverage"].includes(name))
          continue;
        const full = resolvePath(dir, name);
        if (statSync(full).isDirectory()) walk(full);
        else if (/\.(ts|tsx)$/.test(name) && !/\.test\./.test(name)) {
          const src = readFileSync(full, "utf8");
          if (
            /["']?\b(I|KEY|IDR|INTRA|P|INTER|B|Intra|P-Inter|B-Inter)["']?\s*:\s*["']#[0-9a-fA-F]{3,8}["']/.test(
              src,
            )
          ) {
            offenders.push(full.slice(frontend.length + 1));
          }
        }
      }
    };
    walk(frontend);
    expect(offenders).toEqual([]);
  });
});
