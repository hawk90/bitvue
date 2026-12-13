/**
 * The whole codec mode registry, pinned (#650): every codec key, its modes in order, F-keys,
 * labels, descriptions and info-overlay flags. Moving the per-codec tables to other files must
 * leave this snapshot unchanged.
 */
import { describe, expect, it } from "vitest";
import {
  CODEC_MODE_REGISTRY,
  LEGACY_MODE_ENTRIES,
  getDefaultModeForCodec,
  getFKeyForMode,
  getInfoOverlaysForCodec,
  getMainModesForCodec,
  getModeByFKey,
  getModesForCodec,
  resolveModeEntry,
} from "../../utils/codecModeRegistry";

const CODEC_KEYS = Object.keys(CODEC_MODE_REGISTRY);

describe("codec mode registry snapshot (#650)", () => {
  it("has the same codec keys in the same order", () => {
    expect(CODEC_KEYS).toMatchSnapshot();
  });

  it.each(CODEC_KEYS)("%s: full entry list", (codec) => {
    expect(CODEC_MODE_REGISTRY[codec]).toMatchSnapshot();
  });

  it("aliases share one list: the same keys point at the same array", () => {
    const groups = new Map<unknown, string[]>();
    for (const k of CODEC_KEYS) {
      const list = CODEC_MODE_REGISTRY[k];
      groups.set(list, [...(groups.get(list) ?? []), k]);
    }
    expect([...groups.values()]).toEqual([
      ["HEVC", "H265", "H.265"],
      ["VVC", "H266", "H.266"],
      ["AV1"],
      ["VP9"],
      ["AVC", "H264", "H.264"],
      ["MPEG2", "MPEG-2"],
      ["AVS3"],
      ["JPEGXS", "JPEG XS", "JPEG-XS"],
      ["VC3", "VC-3", "DNXHD", "DNXHR"],
    ]);
  });

  it("default list (no codec / unknown codec)", () => {
    expect(getModesForCodec(null)).toMatchSnapshot();
    expect(getModesForCodec("nope")).toBe(getModesForCodec(null));
    expect(getModesForCodec("")).toBe(getModesForCodec(null));
    expect(getModesForCodec("  av1 ")).toBe(CODEC_MODE_REGISTRY.AV1);
    expect(getDefaultModeForCodec(null)).toBe("overview");
  });

  it("legacy entries", () => {
    expect(LEGACY_MODE_ENTRIES).toMatchSnapshot();
  });

  it.each(CODEC_KEYS)(
    "%s: derived views (main, overlays, F-key map)",
    (codec) => {
      const fkeys = Array.from({ length: 12 }, (_, i) => [
        i + 1,
        getModeByFKey(codec, i + 1),
      ]);
      const main = getMainModesForCodec(codec).map((m) => m.mode);
      const overlays = getInfoOverlaysForCodec(codec).map((m) => m.mode);
      expect({
        default: getDefaultModeForCodec(codec),
        main,
        overlays,
        fkeys,
        fkeyOfEach: [...main, ...overlays].map((m) => getFKeyForMode(codec, m)),
      }).toMatchSnapshot();
    },
  );

  it("resolveModeEntry prefers the codec entry, then the legacy one", () => {
    const av1 = CODEC_MODE_REGISTRY.AV1;
    expect(resolveModeEntry("cdef-filter", av1)?.label).toBe("CDEF Filter");
    expect(resolveModeEntry("overview", av1)?.description).toBe(
      "Decoded picture, no file loaded",
    );
    expect(
      resolveModeEntry("overview", getModesForCodec(null))?.description,
    ).toBe("No file loaded");
    expect(resolveModeEntry("residuals", av1)?.label).toBe("Residuals");
    expect(resolveModeEntry("sao", av1)).toBeNull();
  });
});
