import assert from "node:assert/strict";
import { test } from "node:test";
import { PreviewCache, previewKey, previewSize } from "../src/lib/preview-cache.ts";

const device = { server: "a", code: "123456", hostKey: "host" };
const key = previewKey(device)!;

test("设备快照：中转、设备公钥和控制码必须全部相符，旧记录不猜测身份", () => {
  assert.notEqual(key, previewKey({ ...device, server: "b" }));
  assert.notEqual(key, previewKey({ ...device, hostKey: "new" }));
  assert.notEqual(key, previewKey({ ...device, code: "654321" }));
  assert.equal(previewKey({ ...device, hostKey: null }), null);
  assert.equal(previewKey({ ...device, server: "" }), null);
});

test("设备快照：横竖屏都按比例生成小图，不放大小画面", () => {
  assert.deepEqual(previewSize(3840, 2160), { width: 480, height: 270 });
  assert.deepEqual(previewSize(1080, 1920), { width: 152, height: 270 });
  assert.deepEqual(previewSize(160, 100), { width: 160, height: 100 });
  assert.equal(previewSize(0, 64), null);
  assert.equal(previewSize(100, NaN), null);
});

test("设备快照：清除优先于异步加载、编码，旧帧不落盘", async () => {
  const read = Promise.withResolvers<{ jpeg: string; capturedAt: number }>();
  const frame = Promise.withResolvers<string>();
  const writes: (string | null)[] = [];
  const cache = new PreviewCache({ load: () => read.promise, save: async (_, jpeg) => { writes.push(jpeg); }, metal: async () => null });
  const loading = cache.load(key);
  const capture = cache.capture(key, () => frame.promise);
  await cache.clear(key, true);
  read.resolve({ jpeg: "old", capturedAt: 1 });
  frame.resolve("stale");
  await loading;
  assert.equal(await capture, false);
  assert.equal(cache.get(key), null);
  assert.deepEqual(writes, [null]);
});

test("设备快照：写盘与删除按顺序完成，不能恢复已经移除的画面", async () => {
  const writes: (string | null)[] = [];
  const started = Promise.withResolvers<void>();
  const first = Promise.withResolvers<void>();
  const cache = new PreviewCache({ load: async () => null, metal: async () => null, save: async (_, jpeg) => {
    writes.push(jpeg);
    if (jpeg) { started.resolve(); await first.promise; }
  } });
  const save = cache.capture(key, async () => "frame");
  await started.promise;
  const clear = cache.clear(key);
  assert.equal(cache.get(key), null);
  first.resolve();
  assert.equal(await save, false);
  await clear;
  assert.deepEqual(writes, ["frame", null]);
  assert.equal(cache.get(key), null);
});

test("设备快照：手动更新比晚到的自动快照优先，空帧和写盘失败保留原图", async () => {
  const late = Promise.withResolvers<string>();
  const cache = new PreviewCache({ load: async () => ({ jpeg: "original", capturedAt: 1234 }), metal: async () => null,
    save: async (_, jpeg) => { if (jpeg === "fail") throw Error("disk full"); } });
  await cache.load(key);
  assert.equal(cache.get(key)?.capturedAt, 1234);
  const before = cache.capture(key, () => late.promise);
  assert.equal(await cache.capture(key, async () => "new"), true);
  late.resolve("old");
  assert.equal(await before, false);
  assert.equal(await cache.capture(key, async () => null), false);
  await assert.rejects(cache.capture(key, async () => "fail"));
  assert.equal(cache.get(key)?.src, "data:image/jpeg;base64,new");
});
