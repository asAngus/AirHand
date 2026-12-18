// 执行鸿蒙真实控制器的连接状态机，替换原生桥、持久化和计时器。
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { test } from "node:test";
import { pathToFileURL } from "node:url";
import { runInNewContext } from "node:vm";

const ETS_ROOT = process.env.AIRHAND_OHOS_ETS_ROOT
  ? pathToFileURL(process.env.AIRHAND_OHOS_ETS_ROOT.replace(/\/?$/, "/"))
  : new URL("../../ohos/entry/src/main/ets/", import.meta.url);

function code(path: string) {
  return readFileSync(new URL(path + ".ets", ETS_ROOT), "utf8")
    .replace(/^import[\s\S]*?from '[^']+';\r?\n/gm, "").replace(/^export /gm, "");
}

type Reply = { ok?: any; err?: { kind: string; detail?: string } };

function saved(serverId: string, resume: string, suffix = "a") {
  return {
    code: "123456", serverId, name: "远端 " + serverId, hostOs: "macOS",
    hostKey: suffix.repeat(64), resume, mouseMode: "touchpad", privacy: false,
    swapCtrlCommand: false, lastConnectedAt: 1,
  };
}

function harness() {
  const requests: any[] = [], syncRequests: any[] = [], savedSnapshots: any[][] = [];
  const loops: Array<(event: string) => void> = [];
  const timers = new Map<number, { delay: number; callback: () => void }>();
  const pendingReplies: Array<(command: any) => Promise<Reply>> = [];
  let timerId = 0;

  const controller = code("model/AirhandController")
    .replace("private static instance: AirhandController = new AirhandController();",
      "private static instance: AirhandController;");
  const js = stripTypeScriptTypes([
    code("model/Types"), controller, "globalThis.Controller = AirhandController;",
  ].join("\n"));
  const settings = {
    preset: "balanced", codec: "h264", audio: true, privacy: false,
    mouseMode: "touchpad", terminalFont: 14,
  };
  const context: any = {
    AirhandStorage: class {
      saveDevices(devices: any[]) { savedSnapshots.push(structuredClone(devices)); }
    },
    defaultServers: () => [], defaultSettings: () => ({ ...settings }),
    exportServersJson: () => "", parseImportedConfig: () => ({ servers: [], devices: [] }),
    bridge: {
      ctlCallAsync: async (_handle: number, raw: string) => {
        const command = JSON.parse(raw);
        requests.push(command);
        const reply = pendingReplies.shift();
        if (!reply) throw new Error("unexpected async bridge call: " + command.cmd);
        return JSON.stringify(await reply(command));
      },
      ctlCall: (_handle: number, raw: string) => {
        syncRequests.push(JSON.parse(raw));
        return "{\"ok\":null}";
      },
      ctlStartSessionLoop: (_handle: number, _sid: number, _audio: boolean,
        event: (value: string) => void) => loops.push(event),
      ctlStopSessionLoop: () => {}, ctlAttachSurface: () => {}, ctlDetachSurface: () => {},
    },
    InputBuilder: {}, deviceInfo: {}, pasteboard: {}, hilog: {},
    setTimeout: (callback: () => void, delay: number) => {
      const id = ++timerId;
      timers.set(id, { callback, delay });
      return id;
    },
    clearTimeout: (id: number) => timers.delete(id),
  };
  runInNewContext(js, context);
  const ctl: any = new context.Controller();
  ctl.handles = new Map([["s1", 11], ["s2", 22]]);
  ctl.serverStates = new Map([
    ["s1", { serverId: "s1", state: "connected" }],
    ["s2", { serverId: "s2", state: "connected" }],
  ]);
  ctl.devices = [saved("s1", "01".repeat(16)), saved("s2", "02".repeat(16), "b")];

  return {
    ctl, requests, syncRequests, savedSnapshots, loops, timers,
    reply(value: Reply | ((command: any) => Promise<Reply> | Reply)) {
      pendingReplies.push(async command => typeof value === "function" ? await value(command) : value);
    },
    async runTimer() {
      const entry = [...timers.entries()][0];
      assert.ok(entry, "expected a reconnect timer");
      timers.delete(entry[0]);
      entry[1].callback();
      await new Promise<void>(resolve => setImmediate(resolve));
    },
  };
}

function connectRequests(h: ReturnType<typeof harness>) {
  return h.requests.filter(request => request.cmd === "connect");
}

test("手动连接遇到已撤销凭证只去掉凭证重试一次，并保存新凭证", async () => {
  for (const kind of ["desktop", "terminal"] as const) {
    const h = harness();
    h.reply({ err: { kind: "kicked" } });
    h.reply({ ok: { sid: 7, hostKey: "a".repeat(64), resume: new Array(16).fill(9) } });

    assert.equal(await h.ctl.connectSession(kind, "123456", "s1", "246810"), true);
    const attempts = connectRequests(h);
    assert.equal(attempts.length, 2);
    assert.deepEqual(attempts.map(call => call.resume), [new Array(16).fill(1), null]);
    assert.deepEqual(attempts.map(call => call.hostKey), ["a".repeat(64), "a".repeat(64)]);
    assert.deepEqual(attempts.map(call => call.pairing), ["246810", "246810"]);
    assert.deepEqual(attempts.map(call => call.terminal), kind === "terminal" ? [true, true] : [undefined, undefined]);
    assert.equal(h.ctl.getSession().phase, "live");
    assert.equal(h.ctl.getDevices().find((d: any) => d.serverId === "s1").resume, "09".repeat(16));
    assert.equal(h.ctl.getDevices().find((d: any) => d.serverId === "s2").resume, "02".repeat(16));
  }
});

test("对方主动断开后停止自动重连，并仅清除本设备的旧凭证", async () => {
  const h = harness();
  h.reply({ ok: { sid: 8, hostKey: "a".repeat(64), resume: new Array(16).fill(3) } });
  assert.equal(await h.ctl.connectSession("desktop", "123456", "s1"), true);

  h.loops[0](JSON.stringify({ type: "closed", reason: { kind: "kicked" }, retry: false }));
  assert.equal(h.ctl.getSession().phase, "ended");
  assert.equal(h.timers.size, 0);
  assert.equal(connectRequests(h).length, 1);
  assert.equal(h.ctl.getDevices().find((d: any) => d.serverId === "s1").resume, undefined);
  assert.equal(h.ctl.getDevices().find((d: any) => d.serverId === "s2").resume, "02".repeat(16));
  const persisted = h.savedSnapshots.at(-1)!.find(d => d.serverId === "s1");
  assert.equal(persisted.resume, undefined);
  assert.equal(persisted.hostKey, "a".repeat(64));

  h.reply({ ok: { sid: 13, hostKey: "a".repeat(64), resume: new Array(16).fill(8) } });
  assert.equal(await h.ctl.connectSession("desktop", "123456", "s1"), true);
  assert.equal(connectRequests(h)[1].resume, null);
  assert.equal(connectRequests(h)[1].hostKey, persisted.hostKey);
  assert.equal(h.ctl.getSession().sid, 13);
});

test("网络自动重连遇到凭证撤销后停止，清理凭证且不再排队", async () => {
  const h = harness();
  h.reply({ ok: { sid: 9, hostKey: "a".repeat(64), resume: new Array(16).fill(4) } });
  assert.equal(await h.ctl.connectSession("desktop", "123456", "s1"), true);
  h.loops[0](JSON.stringify({ type: "closed", reason: { kind: "serverLost" }, retry: true }));
  assert.deepEqual([...h.timers.values()].map(timer => timer.delay), [1500]);

  h.reply({ err: { kind: "kicked" } });
  await h.runTimer();
  assert.equal(h.ctl.getSession().phase, "failed");
  assert.equal(h.timers.size, 0);
  assert.equal(connectRequests(h).length, 2);
  assert.equal(h.ctl.getDevices().find((d: any) => d.serverId === "s1").resume, undefined);
  assert.equal(h.ctl.getDevices().find((d: any) => d.serverId === "s2").resume, "02".repeat(16));
});

test("自动重连发现对方离线时等待四秒，对方上线后缩短到一百毫秒", async () => {
  const h = harness();
  h.reply({ ok: { sid: 10, hostKey: "a".repeat(64), resume: new Array(16).fill(5) } });
  assert.equal(await h.ctl.connectSession("desktop", "123456", "s1"), true);
  h.loops[0](JSON.stringify({ type: "closed", reason: { kind: "serverLost" }, retry: true }));

  h.reply({ err: { kind: "hostOffline" } });
  await h.runTimer();
  assert.equal(h.ctl.getSession().phase, "waitingHost");
  assert.deepEqual([...h.timers.values()].map(timer => timer.delay), [4000]);

  h.ctl.handleServerEvent("s1", 11, JSON.stringify({ type: "hostOnline", code: 123456 }));
  assert.deepEqual([...h.timers.values()].map(timer => timer.delay), [100]);
  h.reply({ ok: { sid: 11, hostKey: "a".repeat(64), resume: new Array(16).fill(6) } });
  await h.runTimer();
  assert.equal(h.ctl.getSession().phase, "live");
  assert.equal(h.ctl.getSession().sid, 11);
  assert.equal(h.timers.size, 0);
  h.loops[0](JSON.stringify({ type: "closed", reason: { kind: "kicked" }, retry: false }));
  assert.equal(h.ctl.getSession().phase, "live");
  assert.equal(h.ctl.getDevices()[0].resume, "06".repeat(16));
});

test("凭证被撤销后第二次仍被拒绝时保留身份校验并停止", async () => {
  for (const kind of ["kicked", "hostKeyChanged", "pairingRequired"]) {
    const h = harness();
    h.reply({ err: { kind: "kicked" } });
    h.reply({ err: { kind } });
    assert.equal(await h.ctl.connectSession("desktop", "123456", "s1"), false);
    assert.equal(connectRequests(h).length, 2);
    assert.equal(h.ctl.getSession().problem.kind, kind);
    assert.equal(h.ctl.getSession().needsPairing, kind !== "kicked");
    assert.equal(h.ctl.getDevices()[0].hostKey, "a".repeat(64));
    assert.equal(h.timers.size, 0);
  }
});

test("指定服务器不可用或无对应记录时不使用其他服务器的同码凭证", async () => {
  const h = harness();
  h.ctl.servers = [{ id: "s2", enabled: true }];
  assert.equal(await h.ctl.connectSession("desktop", "123456", "removed"), false);
  assert.equal(h.requests.length, 0);
  h.ctl.devices.shift();
  h.reply({ err: { kind: "pairingRequired" } });
  assert.equal(await h.ctl.connectSession("desktop", "123456", "s1"), false);
  assert.equal(h.requests[0].resume, null);
  assert.equal(h.requests[0].hostKey, null);
});

test("没有旧凭证或遇到其他错误时不会额外尝试", async () => {
  for (const problem of [{ kind: "kicked" }, { kind: "busy" }]) {
    const h = harness();
    h.ctl.devices[0].resume = undefined;
    h.reply({ err: problem });
    assert.equal(await h.ctl.connectSession("desktop", "123456", "s1"), false);
    assert.equal(connectRequests(h).length, 1);
    assert.equal(h.timers.size, 0);
  }
});

test("旧连接的迟到响应不会覆盖随后发起的新会话", async () => {
  const h = harness();
  let finishOld: (reply: Reply) => void = () => {};
  h.reply(() => new Promise<Reply>(resolve => { finishOld = resolve; }));
  const old = h.ctl.connectSession("desktop", "123456", "s1");
  await new Promise<void>(resolve => setImmediate(resolve));

  h.reply({ ok: { sid: 12, hostKey: "b".repeat(64), resume: new Array(16).fill(6) } });
  assert.equal(await h.ctl.connectSession("terminal", "123456", "s2"), true);
  finishOld({ err: { kind: "kicked" } });
  assert.equal(await old, false);

  assert.equal(h.ctl.getSession().kind, "terminal");
  assert.equal(h.ctl.getSession().serverId, "s2");
  assert.equal(h.ctl.getSession().sid, 12);
  assert.equal(h.ctl.getDevices().find((d: any) => d.serverId === "s1").resume, "01".repeat(16));
  assert.equal(h.ctl.getDevices().find((d: any) => d.serverId === "s2").resume, "06".repeat(16));
});
