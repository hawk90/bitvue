/**
 * services/bridge/syntaxHex.ts error paths and boundaries (electronBridgeService.test.ts covers
 * the happy paths): sidecar error responses, a missing bridge, zero-length and out-of-range
 * hex reads, empty and malformed event lists from the select* commands.
 */
import { describe, it, expect, vi } from "vitest";
import {
  getHexRange,
  getFrameSyntax,
  selectUnit,
  selectSyntax,
  selectBitRange,
  selectSpatialBlock,
} from "@/services/bridge/syntaxHex";
import {
  installBridge,
  resetBridgeAfterEach,
  sidecarError,
} from "@/test/fakeBridge";

resetBridgeAfterEach();

const SELECTS = [
  [
    "selectUnit",
    () => selectUnit("A", "OBU_FRAME", 0, 0),
    ["A", "OBU_FRAME", 0, 0],
  ],
  ["selectSyntax", () => selectSyntax("B", "", 0, 0), ["B", "", 0, 0]],
  ["selectBitRange", () => selectBitRange("A", 8, 8), ["A", 8, 8]],
  [
    "selectSpatialBlock",
    () => selectSpatialBlock("B", -1, -1, 0, 0),
    ["B", -1, -1, 0, 0],
  ],
] as const;

describe("select* commands", () => {
  it.each(SELECTS)(
    "%s forwards boundary arguments and returns an empty event list as []",
    async (method, call, args) => {
      const m = vi.fn().mockResolvedValue({ events: [] });
      installBridge({ [method]: m });
      expect(await call()).toEqual([]);
      expect(m.mock.calls[0]).toEqual(args);
    },
  );

  it.each(SELECTS)(
    "%s returns undefined when the response has no events field",
    async (method, call) => {
      installBridge({ [method]: vi.fn().mockResolvedValue({}) });
      expect(await call()).toBeUndefined();
    },
  );

  it.each(SELECTS)(
    "%s rejects with the sidecar's error",
    async (method, call) => {
      const e = sidecarError("NO_STREAM", "stream B is not open");
      installBridge({ [method]: vi.fn().mockRejectedValue(e) });
      await expect(call()).rejects.toBe(e);
    },
  );

  it.each(SELECTS)("%s without a bridge rejects", async (_m, call) => {
    await expect(call()).rejects.toThrow(/window\.bitvue is unavailable/);
  });

  it("selectBitRange passes the resolved syntax_node/bit_range events through", async () => {
    const events = [
      {
        type: "SelectionUpdated",
        stream: "A",
        syntax_node: null,
        bit_range: null,
      },
    ];
    installBridge({ selectBitRange: vi.fn().mockResolvedValue({ events }) });
    expect(await selectBitRange("A", 0, 1)).toBe(events);
  });
});

describe("getHexRange / getFrameSyntax", () => {
  it("a zero-length read returns the bridge's empty byte array", async () => {
    const m = vi
      .fn()
      .mockResolvedValue({ offset: 10, len: 0, bytes: new Uint8Array(0) });
    installBridge({ getHexRange: m });
    const r = await getHexRange("A", 10, 0);
    expect(r.bytes.length).toBe(0);
    expect(m).toHaveBeenCalledWith("A", 10, 0);
  });

  it("a read past the end returns what the sidecar clamped it to", async () => {
    installBridge({
      getHexRange: vi
        .fn()
        .mockResolvedValue({ offset: 98, len: 2, bytes: new Uint8Array(2) }),
    });
    const r = await getHexRange("A", 98, 4096);
    expect(r.len).toBe(2);
  });

  it("getHexRange and getFrameSyntax reject with the sidecar's error", async () => {
    const e1 = sidecarError("OUT_OF_RANGE", "offset past end of file");
    const e2 = sidecarError("NOT_INDEXED", "no unit for frame 5");
    installBridge({
      getHexRange: vi.fn().mockRejectedValue(e1),
      getFrameSyntax: vi.fn().mockRejectedValue(e2),
    });
    await expect(getHexRange("A", -1, 1)).rejects.toBe(e1);
    await expect(getFrameSyntax("A", 5)).rejects.toBe(e2);
  });

  it("a leaf-only syntax tree (no children) is returned as is", async () => {
    const leaf = {
      type: "field",
      name: "show_frame",
      value: "1",
      bit_range: { start_bit: 0, end_bit: 1 },
      node_id: "obu_0.show_frame",
      children: [],
    };
    installBridge({ getFrameSyntax: vi.fn().mockResolvedValue(leaf) });
    expect(await getFrameSyntax("B", 0)).toBe(leaf);
  });

  it("both reject without a bridge", async () => {
    await expect(getHexRange("A", 0, 1)).rejects.toThrow(/unavailable/);
    await expect(getFrameSyntax("A", 0)).rejects.toThrow(/unavailable/);
  });
});
