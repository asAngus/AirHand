import assert from "node:assert/strict";
import { test } from "node:test";
import { sendToDevice } from "../src/lib/device-transfer.ts";

const device = { server: "home:4433", code: "123456", hostKey: "ab".repeat(32), resume: [1, 2, 3] };
const batch = { paths: ["/temp/中文.txt"] };
const quality = { fps: 30, codec: "h264" };
function setup() {
  const calls: any[] = [];
  const link = {
    async connect(code: string, options: any, view: any, _onEvent: any, sync: boolean) {
      calls.push({ code, options, view, sync });
      return { ...device, sid: 3 };
    },
    async saveToDownloads(sid: number, source: any) { calls.push({ sid, source }); return true; },
    async command(command: any) { calls.push(command); },
  };
  const open = {
    ...device, mode: "desktop", state: "live",
    async saveToDownloads(source: any) { calls.push({ reused: source }); return true; },
  };
  const send = (sessions: any[] = [], target = device) =>
    sendToDevice(target as any, batch, link as any, sessions, quality as any, "relayOnly");
  return { link, calls, send, open };
}

test("卡片直传只复用当前服务器、设备、主机公钥匹配的可控桌面", async () => {
  const h = setup();
  assert.equal(await h.send([h.open]), "saved");
  assert.deepEqual(h.calls.splice(0), [{ reused: batch }]);
  assert.equal(await h.send([{ ...h.open, mode: "viewOnly" }]), "blocked");
  assert.equal(await h.send([{ ...h.open, state: "connecting" }]), "blocked");
  assert.equal(await h.send([{ ...h.open, hostKey: "different" }]), "pair");
  assert.equal(await h.send([], { ...device, hostKey: "" }), "pair");
  assert.deepEqual(h.calls, []);
});

test("卡片直传使用保存的配对和路由，关闭音视频和剪贴板，用完释放临时连接", async () => {
  const h = setup();
  assert.equal(await h.send([{ ...h.open, server: "other" }, { ...h.open, code: "222222" }]), "saved");
  assert.deepEqual(h.calls, [{
    code: device.code, view: null, sync: false,
    options: { server: device.server, hostKey: device.hostKey, resume: device.resume, route: "relayOnly",
      audio: false, privacy: false, pairing: null, settings: { ...quality, videoPaused: true }, rememberPairing: true },
  }, { sid: 3, source: batch }, { cmd: "disconnect", sid: 3 }]);
});

test("卡片直传核验回包身份，拒绝错误目标，异常、拒绝和仅观看均释放临时会话", async () => {
  for (const reason of ["failed", "denied", "key", "server", "locked"]) {
    const h = setup();
    h.link.connect = async (_code, _opts, _view, event) => {
      if (reason === "locked") event({ type: "viewOnly", on: true, locked: true });
      return { ...device, hostKey: reason === "key" ? "different" : device.hostKey,
        server: reason === "server" ? "wrong" : device.server, sid: 10 };
    };
    h.link.saveToDownloads = async () => {
      h.calls.push("save");
      if (reason === "failed") throw Error("no disk space");
      return false;
    };
    if (reason === "failed") await assert.rejects(h.send(), /no disk space/);
    else assert.equal(await h.send(), reason === "locked" ? "blocked" : reason === "denied" ? "unconfirmed" : "pair");
    assert.deepEqual(h.calls.pop(), { cmd: "disconnect", sid: 10 });
    assert.deepEqual(h.calls, ["failed", "denied"].includes(reason) ? ["save"] : []);
  }
});
