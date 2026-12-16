// 执行鸿蒙首页卡片与控制器的真实文件落盘逻辑，替换系统文件句柄和网络桥。
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

const ETS_ROOT = new URL("../../ohos/entry/src/main/ets/", import.meta.url);

function code(path: string) {
  return readFileSync(new URL(path + ".ets", ETS_ROOT), "utf8")
    .replace(/^import[\s\S]*?from '[^']+';\r?\n/gm, "").replace(/^export /gm, "");
}

function device(hostKey = "ab".repeat(32)) {
  return { code: "123456", serverId: "saved-server", name: "电脑", hostOs: "Windows", hostKey,
    resume: "01".repeat(16), mouseMode: "touchpad", privacy: false, swapCtrlCommand: false, lastConnectedAt: 1 };
}

function controllerHarness(active: any = null) {
  const calls: any[] = [], syncCalls: any[] = [];
  let asyncCall = async (cmd: any) => cmd.cmd === "connect" ? { ok: { sid: 77, hostKey: "ab".repeat(32) } } : { ok: true };
  const source = code("model/AirhandController")
    .replace("private static instance: AirhandController = new AirhandController();", "private static instance: AirhandController;");
  const js = stripTypeScriptTypes([source, "globalThis.Controller = AirhandController;"].join("\n"));
  const context: any = {
    AirhandStorage: class {}, defaultServers: () => [], defaultSettings: () => ({}),
    bridge: {
      ctlCallAsync: async (_handle: number, raw: string) => {
        const cmd = JSON.parse(raw); calls.push(cmd); return JSON.stringify(await asyncCall(cmd));
      },
      ctlCall: (_handle: number, raw: string) => { syncCalls.push(JSON.parse(raw)); return "{\"ok\":null}"; },
    },
    formatProblem: (p: any) => p.kind ?? "failed",
    resumeHexToArray: (hex: string | undefined) => hex ? Array.from({ length: hex.length / 2 }, (_, i) => Number.parseInt(hex.slice(i * 2, i * 2 + 2), 16)) : null,
    qualityForPreset: (preset: string, codec: string) => ({ preset, codec }),
    deviceInfo: {}, pasteboard: {}, hilog: {}, InputBuilder: {}, exportServersJson() {}, parseImportedConfig() {},
    setTimeout, clearTimeout,
  };
  runInNewContext(js, context);
  const ctl: any = Object.create(context.Controller.prototype);
  const saved = device();
  Object.assign(ctl, { devices: [saved], handles: new Map([["saved-server", 12], ["other-server", 99]]),
    serverStates: new Map([["saved-server", { state: "connected" }]]), session: active,
    pendingHostKey: active?.code === saved.code && active?.serverId === saved.serverId ? saved.hostKey : undefined,
    deviceDropBusy: false });
  return { ctl, saved, calls, syncCalls, respond: (fn: (cmd: any) => Promise<any>) => { asyncCall = fn; } };
}

test("设备卡片优先复用同服务器同设备的可控桌面会话", async () => {
  const active = { kind: "desktop", phase: "live", viewOnly: false, code: "123456", serverId: "saved-server", handle: 21, sid: 9 };
  const h = controllerHarness(active);
  assert.equal(await h.ctl.dropFilesToDevice(h.saved, [{ name: "中.txt", fd: 3 }]), true);
  assert.deepEqual(h.calls, [{ cmd: "dropFiles", sid: 9, files: [{ name: "中.txt", fd: 3 }], downloads: true }]);
  assert.deepEqual(h.syncCalls, []);
});

test("未打开目标桌面时用保存的服务器和公钥建立无画面短会话，落盘后只断开临时会话", async () => {
  const unrelated = { kind: "desktop", phase: "live", viewOnly: false, code: "999999", serverId: "other-server", handle: 99, sid: 4 };
  const h = controllerHarness(unrelated);
  assert.equal(await h.ctl.dropFilesToDevice(h.saved, [{ name: "a.jpg", fd: 6 }]), true);
  assert.equal(h.calls.length, 2);
  assert.deepEqual(h.calls[0], {
    cmd: "connect", code: "123456", resume: new Array(16).fill(1), hostKey: "ab".repeat(32), pairing: null,
    settings: { preset: "saver", codec: "h264", videoPaused: true }, audio: false, privacy: false,
  });
  assert.deepEqual(h.calls[1], { cmd: "dropFiles", sid: 77, files: [{ name: "a.jpg", fd: 6 }], downloads: true });
  assert.deepEqual(h.syncCalls, [{ cmd: "disconnect", sid: 77 }]);
  assert.equal(h.ctl.session, unrelated);
});

test("缺少配对身份、指定服务器离线、旧主机拒绝和并发批次都安全结束", async () => {
  const missing = controllerHarness();
  missing.ctl.devices = [device("")];
  await assert.rejects(missing.ctl.dropFilesToDevice(missing.ctl.devices[0], [{ name: "a", fd: 1 }]), /先连接并完成配对/);
  assert.equal(missing.calls.length, 0);

  const offline = controllerHarness();
  offline.ctl.handles.delete("saved-server");
  await assert.rejects(offline.ctl.dropFilesToDevice(offline.saved, [{ name: "a", fd: 1 }]), /服务器未连接/);
  assert.equal(offline.calls.length, 0);

  const old = controllerHarness();
  old.respond(async (cmd) => cmd.cmd === "connect" ? { ok: { sid: 88, hostKey: "ab".repeat(32) } } : { ok: false });
  assert.equal(await old.ctl.dropFilesToDevice(old.saved, [{ name: "a", fd: 1 }]), false);
  assert.deepEqual(old.syncCalls, [{ cmd: "disconnect", sid: 88 }]);

  const busy = controllerHarness();
  let finishConnect: (value: any) => void = () => {};
  busy.respond((cmd) => cmd.cmd === "connect" ? new Promise(resolve => { finishConnect = resolve; }) : Promise.resolve({ ok: true }));
  const first = busy.ctl.dropFilesToDevice(busy.saved, [{ name: "a", fd: 1 }]);
  await assert.rejects(busy.ctl.dropFilesToDevice(busy.saved, [{ name: "b", fd: 2 }]), /已有一批/);
  finishConnect({ ok: { sid: 90, hostKey: "ab".repeat(32) } });
  assert.equal(await first, true);
});

test("同一设备正在仅观看时不另开会话，短连接返回的身份不符也先断开再拒绝", async () => {
  const viewing = controllerHarness({ kind: "desktop", phase: "live", viewOnly: true, code: "123456",
    serverId: "saved-server", handle: 12, sid: 5 });
  await assert.rejects(viewing.ctl.dropFilesToDevice(viewing.saved, [{ name: "a", fd: 1 }]), /仅观看或不可控制/);
  assert.equal(viewing.calls.length, 0);

  const changed = controllerHarness();
  changed.respond(async (cmd) => cmd.cmd === "connect" ? { ok: { sid: 91, hostKey: "cd".repeat(32) } } : { ok: true });
  await assert.rejects(changed.ctl.dropFilesToDevice(changed.saved, [{ name: "a", fd: 1 }]), /身份已变化/);
  assert.equal(changed.calls.length, 1);
  assert.deepEqual(changed.syncCalls, [{ cmd: "disconnect", sid: 91 }]);
});

function pageHarness() {
  const page = code("pages/Index").split(/^  @Builder/m)[0]
    .replace("@Entry\n@Component\nstruct ", "class ").replaceAll("@State ", "");
  const js = stripTypeScriptTypes([code("utils/FileDrop"), page, "}", "new Index()"].join("\n"));
  const opened: string[] = [], closed: number[] = [], notices: string[] = [];
  let finish: (ok: boolean) => void = () => {};
  const ctl = { getSettings: () => ({}), dropFilesToDevice: () => new Promise<boolean>(resolve => { finish = resolve; }) };
  const pad: any = runInNewContext(js, {
    AirhandController: { get: () => ctl },
    promptAction: { showToast: ({ message }: { message: string }) => notices.push(message) },
    DragResult: { DRAG_FAILED: 1, DRAG_SUCCESSFUL: 0, DROP_DISABLED: 4, DROP_ENABLED: 3 }, DragBehavior: { COPY: 0 },
    uniformTypeDescriptor: { UniformDataType: { FILE_URI: "fileUri", FILE: "file", IMAGE: "img", VIDEO: "video", AUDIO: "audio" } },
    fileUri: { FileUri: class { name: string; constructor(uri: string) { this.name = decodeURIComponent(uri.split("/").pop()!); } } },
    fs: { OpenMode: { READ_ONLY: 0 }, openSync: (uri: string) => ({ fd: opened.push(uri) }),
      statSync: () => ({ isFile: () => true }), closeSync: (file: any) => closed.push(file.fd) },
  });
  const event = () => ({ result: -1, dragBehavior: -1, setResult(value: number) { this.result = value; },
    getData: () => ({ getRecords: () => [{ getTypes: () => ["fileUri"], getEntry: () => ({ oriUri: "file://docs/a.txt" }) }] }) });
  return { pad, dev: device(), event, opened, closed, notices, finish: (ok: boolean) => finish(ok) };
}

test("首页设备卡片高亮并在整批发送期间拒绝第二批，完成后释放文件句柄", async () => {
  const h = pageHarness();
  const over = h.event();
  h.pad.dragOverDevice(over, h.dev);
  assert.equal(h.pad.dropHoverKey, "saved-server:123456");
  assert.equal(over.result, 3);
  const dropped = h.event();
  const done = h.pad.dropOnDevice(dropped, h.dev);
  assert.equal(dropped.result, 0);
  assert.equal(h.pad.dropBusyKey, "saved-server:123456");
  const second = h.event();
  h.pad.dragOverDevice(second, h.dev);
  assert.equal(second.result, 4);
  h.finish(true);
  await done;
  assert.deepEqual(h.closed, [1]);
  assert.equal(h.pad.dropBusyKey, "");
  assert.match(h.notices.at(-1) ?? "", /保存到对方下载目录/);
});
