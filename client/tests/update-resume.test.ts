import assert from "node:assert/strict";
import { test } from "node:test";
import { resumeAfterUpdate, updateDesktops, watchUpdateDesktops } from "../src/lib/update-resume.ts";

const identity = { server: "relay", hostKey: "public", lastUsed: 1_792_000_000_000, viewOnly: false };
const device = { ...identity, code: "111111", resume: [42], quality: { codec: "h264" } };
const session = {
  kind: "desktop", mode: "desktop", state: "live", sid: 3, id: "s3",
  server: device.server, hostKey: device.hostKey, code: device.code,
};

function source() {
  const state = {
    devicesSaved: true, devices: [device], servers: [{ server: "relay" }], sessions: [], view: "home", draft: {},
  } as any;
  let sync = () => {};
  return {
    get: () => state,
    subscribe(fn: () => void) { sync = fn; return () => { sync = () => {}; }; },
    changed() { sync(); },
  };
}

test("macOS 更新只交接在线且已记住身份的桌面，不复制控制码或凭证", () => {
  const st = source().get();
  st.devices = [{ ...device, lastUsed: device.lastUsed + 739 }];
  st.sessions = [session, { ...session, mode: "viewOnly" }, { ...session, kind: "tunnel" },
    { ...session, kind: "terminal" }, { ...session, mode: "extension" }, { ...session, mode: "application" },
    { ...session, code: "222222" }, { ...session, state: "waiting" }, { ...session, sid: null },
    { ...session, hostKey: "different" }, { ...session, server: "other" }];
  assert.deepEqual(updateDesktops(st), [identity, { ...identity, viewOnly: true }]);
  st.devices = [{ ...device, resume: null }];
  assert.deepEqual(updateDesktops(st), []);
  st.devices = [device];
  st.devicesSaveFailed = true;
  assert.deepEqual(updateDesktops(st), []);
});

test("模式和在线状态改变时依次更新快照，移除会话后解除监听", async () => {
  const store = source();
  let notify = () => {};
  const s = { ...session, subscribe(fn: () => void) { notify = fn; return () => { notify = () => {}; }; } };
  const writes: unknown[] = [];
  const stop = watchUpdateDesktops(store, {
    snapshot: async (list) => { await Promise.resolve(); writes.push(list); },
    take: async () => [],
  });
  store.get().sessions = [s];
  store.changed();
  notify();
  s.mode = "viewOnly";
  notify();
  s.state = "closed";
  notify();
  store.get().sessions = [];
  store.changed();
  await new Promise<void>((resolve) => setImmediate(resolve));
  stop();
  assert.deepEqual(writes, [[], [identity], [{ ...identity, viewOnly: true }], []]);
});

test("StrictMode 首次挂载撤销后不再写入旧快照", async () => {
  const store = source();
  const writes: unknown[] = [];
  const bridge = { snapshot: async (list: unknown[]) => { writes.push(list); }, take: async () => [] };
  watchUpdateDesktops(store, bridge)();
  const stop = watchUpdateDesktops(store, bridge);
  await new Promise<void>((resolve) => setImmediate(resolve));
  stop();
  assert.deepEqual(writes, [[]]);
});

test("只用原身份与续连凭证按原模式恢复，重复交接不重复连接", async () => {
  const store = source();
  const st = store.get();
  st.devices.push({ ...device, server: "other", code: "222222" });
  st.servers.push({ server: "other" });
  const target = { ...identity, viewOnly: true };
  const calls: unknown[] = [];
  await resumeAfterUpdate(store, {
    take: async () => [target, target, { ...identity, server: "other" }], snapshot: async () => {},
  }, async (code, quality, opts) => {
    calls.push({ code, quality, opts });
    st.view = code;
    st.sessions.push({ id: code, code, server: opts?.server });
  }, new AbortController().signal);
  assert.deepEqual(calls, [
    { code: "111111", quality: device.quality, opts: { server: "relay", mode: "viewOnly", resumeOnly: true } },
    { code: "222222", quality: device.quality, opts: { server: "other", mode: "desktop", resumeOnly: true } },
  ]);
});

test("身份或时间变化、设备匹配不唯一、丢失凭证、中转移除及用户操作均阻止自动连接", async () => {
  for (const patch of [
    { devices: [{ ...device, hostKey: "changed" }] }, { devices: [{ ...device, lastUsed: device.lastUsed + 1000 }] },
    { devices: [device, { ...device, code: "222222" }] }, { devices: [{ ...device, resume: null }] },
    { servers: [] }, { view: "settings" }, { draft: { busy: true } }, { draft: { code: "123" } },
    { sessions: [session] }, { devicesSaved: false }, { cancel: true },
  ]) {
    const store = source();
    const abort = new AbortController();
    Object.assign(store.get(), patch);
    await resumeAfterUpdate(store, {
      take: async () => { if (patch.cancel) abort.abort(); return [identity]; },
      snapshot: async () => {},
    }, async () => { assert.fail("unexpected restore"); }, abort.signal);
  }
});
