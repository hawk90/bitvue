/**
 * LRUCache / FrameDataCache (utils/lruCache.ts): capacity boundaries, re-inserting a key,
 * eviction order, entries larger than the memory limit, and a model-based property test
 * (seeded random operation sequences checked against a plain recency list).
 */
import { describe, it, expect, vi } from "vitest";
import {
  LRUCache,
  FrameDataCache,
  createFrameDataCache,
} from "@/utils/lruCache";
import { seededRandom, randInt } from "@/test/seededRandom";

function countCache(maxSize: number) {
  const evicted: Array<[string, number]> = [];
  const cache = new LRUCache<string, number>({
    maxSize,
    onEvict: (k, v) => evicted.push([k, v]),
  });
  return { cache, evicted };
}

function memCache(maxMemory: number, maxSize = 100) {
  const evicted: string[] = [];
  const cache = new LRUCache<string, number>({
    maxSize,
    maxMemory,
    sizeEstimator: (v) => v,
    onEvict: (k) => evicted.push(k),
  });
  return { cache, evicted };
}

describe("LRUCache capacity boundaries", () => {
  it("maxSize 0 keeps nothing: every insert is evicted at once", () => {
    const { cache, evicted } = countCache(0);
    cache.set("a", 1);
    expect(cache.size).toBe(0);
    expect(cache.has("a")).toBe(false);
    expect(cache.get("a")).toBeUndefined();
    expect(evicted).toEqual([["a", 1]]);
    expect(cache.memoryUsage).toBe(0);
  });

  it("maxSize 1 keeps only the newest key", () => {
    const { cache, evicted } = countCache(1);
    cache.set("a", 1);
    cache.set("b", 2);
    expect(cache.keys()).toEqual(["b"]);
    expect(evicted).toEqual([["a", 1]]);
  });

  it("maxSize 1: re-setting the one key keeps it, and hands the old value to onEvict (#899)", () => {
    const { cache, evicted } = countCache(1);
    cache.set("a", 1);
    cache.set("a", 2);
    expect(cache.get("a")).toBe(2);
    expect(cache.size).toBe(1);
    expect(evicted).toEqual([["a", 1]]);
  });

  it("re-setting a key to the same value is not a replacement (#899)", () => {
    const { cache, evicted } = countCache(3);
    const obj = { n: 1 };
    const objCache = new LRUCache<string, { n: number }>({
      maxSize: 3,
      onEvict: (k, v) => evicted.push([k, v.n]),
    });
    objCache.set("o", obj);
    objCache.set("o", obj);
    cache.set("a", 1);
    cache.set("a", 1);
    expect(evicted).toEqual([]);
    objCache.set("o", { n: 1 }); // equal contents, a different object: replaced
    expect(evicted).toEqual([["o", 1]]);
  });

  it("onEvict for a replaced value sees the new value already in place (#899)", () => {
    const seen: Array<number | undefined> = [];
    const cache: LRUCache<string, number> = new LRUCache<string, number>({
      maxSize: 2,
      onEvict: (k) => seen.push(cache.values()[cache.keys().indexOf(k)]),
    });
    cache.set("a", 1);
    cache.set("a", 2);
    expect(seen).toEqual([2]);
  });

  it("exactly maxSize entries fit; one more evicts the least recently used", () => {
    const { cache, evicted } = countCache(3);
    cache.set("a", 1);
    cache.set("b", 2);
    cache.set("c", 3);
    expect(evicted).toEqual([]);
    cache.set("d", 4);
    expect(evicted).toEqual([["a", 1]]);
    expect(cache.has("a")).toBe(false);
  });
});

describe("LRUCache recency", () => {
  it("get moves a key to most recent, so the other one is evicted", () => {
    const { cache, evicted } = countCache(2);
    cache.set("a", 1);
    cache.set("b", 2);
    expect(cache.get("a")).toBe(1);
    cache.set("c", 3);
    expect(evicted.map(([k]) => k)).toEqual(["b"]);
  });

  it("has does not change recency", () => {
    const { cache, evicted } = countCache(2);
    cache.set("a", 1);
    cache.set("b", 2);
    expect(cache.has("a")).toBe(true);
    cache.set("c", 3);
    expect(evicted.map(([k]) => k)).toEqual(["a"]);
  });

  it("re-setting an existing key makes it most recent", () => {
    const { cache, evicted } = countCache(2);
    cache.set("a", 1);
    cache.set("b", 2);
    cache.set("a", 10);
    cache.set("c", 3);
    // ["a", 1] is the replaced value (#899); "b" is the eviction.
    expect(evicted).toEqual([
      ["a", 1],
      ["b", 2],
    ]);
    expect(cache.get("a")).toBe(10);
  });

  it("get of the head key and of a missing key are harmless", () => {
    const { cache } = countCache(2);
    expect(cache.get("missing")).toBeUndefined();
    cache.set("a", 1);
    expect(cache.get("a")).toBe(1);
    expect(cache.get("a")).toBe(1);
    expect(cache.size).toBe(1);
  });

  it("evicts in least-recently-used order when shrunk with resize", () => {
    const { cache, evicted } = countCache(5);
    for (const k of ["a", "b", "c", "d", "e"]) cache.set(k, 0);
    cache.get("a");
    cache.get("c");
    cache.resize(2);
    expect(evicted.map(([k]) => k)).toEqual(["b", "d", "e"]);
    expect(cache.keys().sort()).toEqual(["a", "c"]);
  });

  it("resize to a larger size evicts nothing", () => {
    const { cache, evicted } = countCache(2);
    cache.set("a", 1);
    cache.set("b", 2);
    cache.resize(10);
    expect(evicted).toEqual([]);
    cache.set("c", 3);
    expect(cache.size).toBe(3);
  });
});

describe("LRUCache delete / clear", () => {
  it("delete returns true once, then false; a missing key is false", () => {
    const { cache, evicted } = countCache(3);
    cache.set("a", 1);
    expect(cache.delete("a")).toBe(true);
    expect(cache.delete("a")).toBe(false);
    expect(cache.delete("never")).toBe(false);
    expect(evicted).toEqual([]);
  });

  it("deleting the head, middle and tail keeps the list linked", () => {
    const { cache, evicted } = countCache(10);
    for (const k of ["a", "b", "c", "d", "e"]) cache.set(k, 0);
    cache.delete("e"); // head
    cache.delete("a"); // tail
    cache.delete("c"); // middle
    expect(cache.keys().sort()).toEqual(["b", "d"]);
    cache.resize(1);
    expect(evicted.map(([k]) => k)).toEqual(["b"]);
    expect(cache.keys()).toEqual(["d"]);
  });

  it("the cache works after clear", () => {
    const { cache } = memCache(100);
    cache.set("a", 10);
    cache.clear();
    expect(cache.size).toBe(0);
    expect(cache.memoryUsage).toBe(0);
    expect(cache.values()).toEqual([]);
    cache.set("b", 5);
    expect(cache.values()).toEqual([5]);
    expect(cache.memoryUsage).toBe(5);
  });

  it("delete gives the entry's memory back (#897)", () => {
    const { cache, evicted } = memCache(10);
    cache.set("a", 3);
    cache.set("b", 4);
    cache.delete("a");
    expect(cache.memoryUsage).toBe(4);
    cache.delete("b");
    expect(cache.memoryUsage).toBe(0);
    // the freed memory is usable again: 10 fits without evicting anything
    cache.set("c", 10);
    expect(evicted).toEqual([]);
    // an explicit delete is not an eviction
    expect(cache.has("c")).toBe(true);
  });

  it("clear reports every entry to onEvict, least recently used first (#897)", () => {
    const { cache, evicted } = countCache(10);
    cache.set("a", 1);
    cache.set("b", 2);
    cache.set("c", 3);
    cache.get("a");
    cache.clear();
    expect(evicted).toEqual([
      ["b", 2],
      ["c", 3],
      ["a", 1],
    ]);
    expect(cache.size).toBe(0);
  });

  it("an onEvict that reads the cache during clear sees it already empty", () => {
    const seen: number[] = [];
    const cache: LRUCache<string, number> = new LRUCache<string, number>({
      maxSize: 5,
      onEvict: () => seen.push(cache.size),
    });
    cache.set("a", 1);
    cache.set("b", 2);
    cache.clear();
    expect(seen).toEqual([0, 0]);
  });
});

describe("LRUCache memory limit", () => {
  it("counts each entry as 1 without a size estimator", () => {
    const { cache } = countCache(10);
    cache.set("a", 100);
    cache.set("b", 200);
    expect(cache.memoryUsage).toBe(2);
  });

  it("memory exactly at the limit stays; one byte over evicts the oldest", () => {
    const { cache, evicted } = memCache(10);
    cache.set("a", 4);
    cache.set("b", 6);
    expect(cache.memoryUsage).toBe(10);
    expect(evicted).toEqual([]);
    cache.set("c", 1);
    expect(evicted).toEqual(["a"]);
    expect(cache.memoryUsage).toBe(7);
  });

  it("an entry larger than the whole limit evicts everything, itself included", () => {
    const { cache, evicted } = memCache(10);
    cache.set("a", 3);
    cache.set("big", 11);
    expect(evicted).toEqual(["a", "big"]);
    expect(cache.size).toBe(0);
    expect(cache.memoryUsage).toBe(0);
  });

  it("a size-0 entry never pushes memory over the limit", () => {
    const { cache, evicted } = memCache(0);
    cache.set("a", 0);
    cache.set("b", 0);
    expect(evicted).toEqual([]);
    expect(cache.size).toBe(2);
  });

  it("re-setting a key with a larger value evicts down to the limit (#897)", () => {
    const { cache, evicted } = memCache(10);
    cache.set("a", 3);
    cache.set("b", 3);
    // Every re-set also reports the replaced value of "a" first (#899).
    cache.set("a", 6); // 9 <= 10: fits
    expect(evicted).toEqual(["a"]);
    cache.set("a", 8); // 11 > 10: the least recently used ("b") goes
    expect(evicted).toEqual(["a", "a", "b"]);
    expect(cache.memoryUsage).toBe(8);
    cache.set("a", 50); // larger than the whole limit: "a" itself goes
    expect(evicted).toEqual(["a", "a", "b", "a", "a"]);
    expect(cache.memoryUsage).toBe(0);
    expect(cache.size).toBe(0);
  });

  it("re-setting a key with a smaller value lowers the memory used", () => {
    const { cache } = memCache(100);
    cache.set("a", 40);
    cache.set("a", 10);
    expect(cache.memoryUsage).toBe(10);
  });
});

describe("LRUCache property: matches a recency-list model (seeded)", () => {
  it.each([1, 2, 3, 42, 1337])("seed %i", (seed) => {
    const rand = seededRandom(seed);
    const maxSize = randInt(rand, 1, 6);
    const { cache, evicted } = countCache(maxSize);
    // model: keys from least to most recent
    let order: string[] = [];
    const values = new Map<string, number>();
    const modelEvicted: string[] = [];

    for (let step = 0; step < 400; step++) {
      const key = `k${randInt(rand, 0, 9)}`;
      const op = randInt(rand, 0, 3);
      if (op === 0) {
        const v = randInt(rand, 0, 1000);
        if (values.has(key) && values.get(key) !== v) modelEvicted.push(key);
        order = order.filter((k) => k !== key);
        order.push(key);
        values.set(key, v);
        while (order.length > maxSize) {
          const lru = order.shift()!;
          values.delete(lru);
          modelEvicted.push(lru);
        }
        cache.set(key, v);
      } else if (op === 1) {
        const got = cache.get(key);
        expect(got).toBe(values.get(key));
        if (values.has(key)) {
          order = order.filter((k) => k !== key);
          order.push(key);
        }
      } else if (op === 2) {
        expect(cache.has(key)).toBe(values.has(key));
      } else {
        expect(cache.delete(key)).toBe(values.has(key));
        order = order.filter((k) => k !== key);
        values.delete(key);
      }
      expect(cache.size).toBe(order.length);
      expect(cache.size).toBeLessThanOrEqual(maxSize);
    }
    expect(evicted.map(([k]) => k)).toEqual(modelEvicted);
    expect(cache.keys().sort()).toEqual([...order].sort());
  });
});

describe("LRUCache property: memory accounting matches a model (seeded, #897)", () => {
  it.each([1, 2, 3, 42, 1337, 9001])("seed %i", (seed) => {
    const rand = seededRandom(seed);
    const maxSize = randInt(rand, 1, 6);
    const maxMemory = randInt(rand, 0, 40);
    const evicted: string[] = [];
    const cache = new LRUCache<string, number>({
      maxSize,
      maxMemory,
      sizeEstimator: (v) => v,
      onEvict: (k) => evicted.push(k),
    });
    // model: [key, size] from least to most recent
    let order: Array<[string, number]> = [];
    const modelEvicted: string[] = [];
    const used = () => order.reduce((n, [, v]) => n + v, 0);
    const evictModel = () => {
      while (order.length > maxSize) modelEvicted.push(order.shift()![0]);
      while (used() > maxMemory && order.length > 0)
        modelEvicted.push(order.shift()![0]);
    };

    for (let step = 0; step < 400; step++) {
      const key = `k${randInt(rand, 0, 7)}`;
      const op = randInt(rand, 0, 4);
      if (op <= 1) {
        const v = randInt(rand, 0, 15);
        const old = order.find(([k]) => k === key);
        if (old && old[1] !== v) modelEvicted.push(key);
        order = order.filter(([k]) => k !== key);
        order.push([key, v]);
        evictModel();
        cache.set(key, v);
      } else if (op === 2) {
        const hit = order.find(([k]) => k === key);
        expect(cache.get(key)).toBe(hit?.[1]);
        if (hit) {
          order = order.filter(([k]) => k !== key);
          order.push(hit);
        }
      } else if (op === 3) {
        expect(cache.delete(key)).toBe(order.some(([k]) => k === key));
        order = order.filter(([k]) => k !== key);
      } else if (randInt(rand, 0, 20) === 0) {
        modelEvicted.push(...order.map(([k]) => k));
        order = [];
        cache.clear();
      }
      expect(cache.memoryUsage).toBe(used());
      expect(cache.memoryUsage).toBeLessThanOrEqual(maxMemory);
      expect(cache.size).toBe(order.length);
    }
    expect(evicted).toEqual(modelEvicted);
  });
});

describe("FrameDataCache", () => {
  it("an entry with nothing but the frame costs the 1000-byte base", () => {
    const c = new FrameDataCache(10, 1);
    c.set(0, { frameIndex: 0, width: 1920, height: 1080 });
    expect(c.getStats()).toEqual({ size: 1, memoryUsage: 1000 });
    expect(c.get(0)?.size).toBe(1000);
    expect(c.has(0)).toBe(true);
    expect(c.has(1)).toBe(false);
  });

  it("a decoded frame adds width*height*4, a thumbnail 0.75 per char, analysis 500", () => {
    const c = new FrameDataCache(10, 100);
    c.set(0, {
      frameIndex: 0,
      width: 10,
      height: 10,
      decodedFrame: "data:",
      thumbnailData: "abcd", // 3 bytes
      analysisData: {},
    });
    expect(c.get(0)?.size).toBe(1000 + 400 + 3 + 500);
  });

  it("rounds a fractional thumbnail size up", () => {
    const c = new FrameDataCache(10, 100);
    c.set(0, { frameIndex: 0, width: 0, height: 0, thumbnailData: "a" });
    expect(c.get(0)?.size).toBe(1001);
  });

  it("negative dimensions count as 0, huge ones are capped at 1 GB", () => {
    const c = new FrameDataCache(10, 10_000);
    c.set(0, { frameIndex: 0, width: -5, height: 100, decodedFrame: "x" });
    expect(c.get(0)?.size).toBe(1000);
    c.set(1, {
      frameIndex: 1,
      width: 1e9,
      height: 1e9,
      decodedFrame: "x",
    });
    expect(c.get(1)?.size).toBe(1000 + 1_000_000_000);
  });

  it("revokes a blob: thumbnail URL on eviction, but not a data: URL", () => {
    const revoke = vi.fn();
    const original = URL.revokeObjectURL;
    URL.revokeObjectURL = revoke;
    const c = createFrameDataCache(1, 100);
    c.set(0, { frameIndex: 0, width: 1, height: 1, thumbnailUrl: "blob:a" });
    c.set(1, { frameIndex: 1, width: 1, height: 1, thumbnailUrl: "data:b" });
    c.set(2, { frameIndex: 2, width: 1, height: 1 });
    expect(revoke).toHaveBeenCalledTimes(1);
    expect(revoke).toHaveBeenCalledWith("blob:a");
    URL.revokeObjectURL = original;
  });

  it("evicts by memory: a 1 MB budget holds no 1920x1080 decoded frame", () => {
    const c = createFrameDataCache(100, 1);
    c.set(0, { frameIndex: 0, width: 1920, height: 1080, decodedFrame: "x" });
    expect(c.has(0)).toBe(false);
    expect(c.getStats().memoryUsage).toBe(0);
  });

  it("clear empties it", () => {
    const c = createFrameDataCache();
    c.set(0, { frameIndex: 0, width: 1, height: 1 });
    c.clear();
    expect(c.getStats()).toEqual({ size: 0, memoryUsage: 0 });
  });

  it("re-setting a frame revokes the blob: URL it replaced, not the one it keeps (#899)", () => {
    const revoke = vi.fn();
    const original = URL.revokeObjectURL;
    URL.revokeObjectURL = revoke;
    const c = createFrameDataCache(10, 100);
    c.set(0, { frameIndex: 0, width: 1, height: 1, thumbnailUrl: "blob:old" });
    c.set(0, { frameIndex: 0, width: 1, height: 1, thumbnailUrl: "blob:new" });
    expect(revoke.mock.calls).toEqual([["blob:old"]]);
    // Same URL again (a new entry object around it): still in use, not revoked.
    c.set(0, { frameIndex: 0, width: 2, height: 2, thumbnailUrl: "blob:new" });
    expect(revoke.mock.calls).toEqual([["blob:old"]]);
    expect(c.get(0)?.thumbnailUrl).toBe("blob:new");
    URL.revokeObjectURL = original;
  });

  it("clear revokes the blob: thumbnail URLs it held (#897)", () => {
    const revoke = vi.fn();
    const original = URL.revokeObjectURL;
    URL.revokeObjectURL = revoke;
    const c = createFrameDataCache(10, 100);
    c.set(0, { frameIndex: 0, width: 1, height: 1, thumbnailUrl: "blob:a" });
    c.set(1, { frameIndex: 1, width: 1, height: 1, thumbnailUrl: "data:b" });
    c.set(2, { frameIndex: 2, width: 1, height: 1, thumbnailUrl: "blob:c" });
    c.clear();
    expect(revoke.mock.calls.map((x) => x[0]).sort()).toEqual([
      "blob:a",
      "blob:c",
    ]);
    URL.revokeObjectURL = original;
  });
});
