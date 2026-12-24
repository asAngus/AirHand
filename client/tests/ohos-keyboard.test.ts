// 直接执行鸿蒙悬浮键盘的 ArkTS 事件处理，保留真实的候选表和输入协议，模拟设备与计时器。
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

function source(name: string) {
  const file = new URL("../../ohos/entry/src/main/ets/" + name + ".ets", import.meta.url);
  return readFileSync(file, "utf8")
    .replace(/^import[\s\S]*?from '[^']+';\r?\n/gm, "")
    .replace(/^export /gm, "");
}

function keyboard(savedOrder: string[] = []) {
  const page = source("pages/RemoteDesktopPage").split(/^  (?:@Builder|build\(\) \{)/m)[0]
    .replace("@Entry\n@Component\nstruct ", "class ").replaceAll("@State ", "");
  const parts = ["utils/InputProtocol", "utils/PinyinData", "utils/PinyinPhrases", "utils/Pinyin"]
    .map(source);
  const code = stripTypeScriptTypes([...parts, page, "}", "new RemoteDesktopPage()"].join("\n"));
  const sent: any[] = [];
  const timers = new Map<number, () => void>();
  const listeners = new Map<string, (...args: any[]) => unknown>();
  const selections: [string, number, number][] = [];
  const calls: string[] = [];
  const orders: string[][] = [];
  const time = { ms: 0 };
  const ime = {
    on(name: string, listener: (...args: any[]) => unknown) {
      assert.ok(!listeners.has(name), "重复注册 " + name);
      listeners.set(name, listener);
    },
    off(name: string) { listeners.delete(name); },
    async attach(show: boolean) {
      assert.ok(listeners.has("setPreviewText") && listeners.has("finishTextPreview"));
      calls.push("attach");
      if (show) calls.push("show");
    },
    async showTextInput() { calls.push("show"); },
    async detach() { calls.push("detach"); },
    async changeSelection(text: string, start: number, end: number) { selections.push([text, start, end]); },
  };
  const emit = (name: string, ...args: any[]) => {
    const fn = listeners.get(name);
    assert.ok(fn, "缺少监听 " + name);
    return fn(...args);
  };
  let notify = () => {};
  const session = { handle: 7, sid: 1, kind: "desktop", phase: "live", platform: "mac", viewOnly: false };
  const pad = runInNewContext(code, {
    AirhandController: { get: () => ({
      sendInput: (events: any[]) => sent.push(...events),
      getSession: () => session,
      getSettings: () => ({ shortcutOrder: [...savedOrder], preset: "balanced" }),
      updateSettings: (settings: { shortcutOrder: string[]; preset: string }) => {
        assert.equal(settings.preset, "balanced");
        orders.push([...settings.shortcutOrder]);
      },
      subscribe: (cb: () => void) => { notify = cb; },
      getContext: () => null,
    }) },
    XComponentController: class {},
    inputMethod: {
      getController: () => ime, TextInputType: { TEXT: 0 }, EnterKeyType: { UNSPECIFIED: 0 },
      KeyboardStatus: { HIDE: 0, SHOW: 1 }, Direction: { CURSOR_LEFT: 3, CURSOR_RIGHT: 4 },
    },
    hilog: { error() {}, info() {} }, promptAction: { showToast() {} },
    KeyCode: { KEYCODE_A: 2017, KEYCODE_Z: 2042, KEYCODE_TAB: 2049, KEYCODE_GRAVE: 2056,
      KEYCODE_META_LEFT: 2076, KEYCODE_META_RIGHT: 2077 },
    KeyType: { Down: 0, Up: 1 },
    SourceType: { TouchScreen: 2 }, TouchType: { Down: 0, Up: 1, Cancel: 3 },
    Date: { now: () => time.ms },
    setTimeout: (cb: () => void) => { timers.set(1, cb); return 1; },
    clearTimeout: (id: number) => timers.delete(id),
  });
  const type = (keys: string) => {
    for (const k of keys) {
      if (/[0-9*#]/.test(k)) pad.onT9KeyPress({ id: k, digit: k });
      else pad.sendPadDirectChar(k);
    }
  };
  const changeSession = (sid: number, phase = "live", viewOnly = false, handle = 7) => {
    // 控制器在原对象上更新连接状态和会话编号。
    Object.assign(session, { sid, phase, viewOnly, handle });
    notify();
  };
  return { pad, type, timers, changeSession, ime, calls, emit, listeners, selections, orders, time,
    events: () => JSON.parse(JSON.stringify(sent)) };
}

const flush = () => new Promise<void>(resolve => setImmediate(resolve));
const replaceAll = { start: -1, end: -1 };

test("四个快捷栏默认 Tab、回车在前，拖动只改顺序，重开后沿用", () => {
  const { pad, orders, events } = keyboard();
  pad.aboutToAppear();
  const bars = ["ime", "menu", "qwerty", "t9"];
  for (const bar of bars) assert.deepEqual([...pad.visibleShortcuts(bar)].slice(0, 2), ["Tab", "Enter"]);
  const before = [...pad.visibleShortcuts("ime")];
  pad.moveShortcut("ime", before.indexOf("Escape"), 0);
  assert.deepEqual([...pad.visibleShortcuts("ime")], ["Escape", ...before.filter(id => id !== "Escape")]);
  pad.moveShortcut("t9", 0, 2);
  assert.equal(orders.length, 2);
  assert.deepEqual(events(), []);
  const reopened = keyboard(orders[1]).pad;
  reopened.aboutToAppear();
  for (const bar of bars) {
    assert.deepEqual([...reopened.visibleShortcuts(bar)], [...pad.visibleShortcuts(bar)]);
    assert.deepEqual([...reopened.visibleShortcuts(bar)].slice(0, 3), ["Tab", "Enter", "Escape"]);
  }
});

test("快捷栏过滤损坏配置，跨平台拖动保留隐藏的 Mac 组合键和菜单专属键", () => {
  const { pad, orders } = keyboard(["MacWindow", "Enter", "Enter", "obsolete", "MacApp", "Tab"]);
  pad.aboutToAppear();
  assert.deepEqual([...pad.visibleShortcuts("ime")].slice(0, 4), ["MacWindow", "Enter", "MacApp", "Tab"]);
  pad.session.platform = "windows";
  const before = [...pad.visibleShortcuts("menu")];
  assert.deepEqual(before.slice(0, 2), ["Enter", "Tab"]);
  assert.ok(!before.includes("MacApp") && !before.includes("MacWindow") && !before.includes("obsolete"));
  assert.ok(before.includes("CtrlAltDelete") && !pad.visibleShortcuts("ime").includes("CtrlAltDelete"));
  pad.moveShortcut("menu", 0, before.length - 1);
  assert.deepEqual([...pad.visibleShortcuts("menu")], [...before.slice(1), "Enter"]);
  assert.equal(orders[0].length, new Set(orders[0]).size);
  assert.ok(!orders[0].includes("obsolete"));
  const mac = keyboard(orders[0]).pad;
  mac.aboutToAppear();
  assert.equal(mac.visibleShortcuts("ime")[0], "MacWindow");
  assert.equal(mac.visibleShortcuts("ime")[2], "MacApp");
  pad.moveShortcut("menu", -1, 0);
  pad.moveShortcut("menu", 1, 1);
  pad.moveShortcut("menu", 0, 100);
  assert.equal(orders.length, 1);
});

test("真实设置保存排序，进程重启和更改画质后仍保留独立副本", () => {
  const store = new Map<string, string>();
  const js = stripTypeScriptTypes([
    source("model/Types"), source("model/Storage"), source("model/AirhandController"),
    "const ctl = AirhandController.get(); ctl.restartServers = () => {}; ctl.init({}); ctl;",
  ].join("\n"));
  const start = () => runInNewContext(js, {
    bridge: { init() {} },
    preferences: { getPreferencesSync: () => ({
      getSync: (key: string, fallback: string) => store.get(key) ?? fallback,
      putSync: (key: string, value: string) => store.set(key, value),
      async flush() {},
    }) },
  });
  const first = start();
  assert.equal(first.getSettings().shortcutOrder, undefined);
  const { pad, orders } = keyboard();
  pad.aboutToAppear();
  pad.moveShortcut("ime", 1, 0);
  first.updateSettings({ ...first.getSettings(), shortcutOrder: orders[0] });
  const second = start();
  const copy = second.getSettings();
  copy.shortcutOrder.reverse();
  assert.deepEqual([...second.getSettings().shortcutOrder], orders[0]);
  second.updateSettings({ ...second.getSettings(), preset: "hd" });
  const settings = start().getSettings();
  assert.equal(settings.preset, "hd");
  assert.deepEqual([...settings.shortcutOrder], orders[0]);
});

test("长按、取消与拖放不误发远程按键，短按仍触发 Tab、回车和 Mac 切换", () => {
  const { pad, events, changeSession, time } = keyboard();
  pad.aboutToAppear();
  const down = (id: string) => pad.shortcutTouch(id, { type: 0 });
  const click = (id: string, ms = 80) => {
    time.ms += ms;
    pad.activateShortcut(id, { source: 2 });
  };
  down("Enter");
  click("Enter", 700);
  down("Tab");
  pad.shortcutTouch("Tab", { type: 3 });
  click("Tab");
  down("Enter");
  pad.moveShortcut("menu", 1, 0);
  click("Enter");
  down("Tab");
  changeSession(2);
  click("Tab");
  assert.deepEqual(events(), []);
  for (const id of ["Tab", "Enter", "MacWindow", "MacApp"]) { down(id); click(id); }
  assert.deepEqual(events().filter((e: any) => e.down).map((e: any) => e.code),
    ["Tab", "Enter", "MetaLeft", "Backquote", "MetaLeft", "Tab"]);
  changeSession(2, "live", true);
  down("Enter");
  click("Enter");
  assert.equal(events().length, 12);
});

test("默认系统键盘在悬浮框预览拼音，选词、联想和预上屏确认各发送一次", async () => {
  const { pad, emit, calls, events } = keyboard();
  pad.aboutToAppear();
  pad.toolbarOpen = true;
  pad.toggleIme();
  await flush();
  assert.deepEqual(calls, ["attach", "show"]);
  assert.equal(pad.toolbarOpen || pad.padOpen, false);
  assert.equal(pad.imeActive, true);
  emit("setPreviewText", "ni", replaceAll);
  emit("setPreviewText", "hao", { start: 2, end: 2 });
  assert.equal(pad.imePreview, "nihao");
  emit("deleteLeft", 1);
  assert.equal(pad.imePreview, "niha");
  emit("sendFunctionKey", {});
  assert.deepEqual(events(), []);
  emit("insertText", "你好");
  emit("finishTextPreview");
  emit("insertText", "世界");
  emit("setPreviewText", "鸿蒙", replaceAll);
  emit("finishTextPreview");
  assert.equal(pad.imePreview, "");
  assert.deepEqual(events(), ["你好", "世界", "鸿蒙"].map(text => ({ type: "text", text })));
  emit("deleteLeft", 2);
  emit("deleteRight", 1);
  emit("moveCursor", 3);
  emit("sendFunctionKey", {});
  assert.deepEqual(events().slice(3), ["Backspace", "Backspace", "Delete", "ArrowLeft", "Enter"]
    .flatMap(code => [true, false].map(down => ({ type: "key", code, down }))));
});

test("收起、退到后台、断线、只读或换机后，旧输入法事件不会串进新会话", async () => {
  for (const reason of ["hide", "background", "disconnect", "viewOnly", "sid", "handle"]) {
    const { pad, emit, listeners, calls, events, changeSession } = keyboard();
    pad.aboutToAppear();
    pad.toggleIme();
    await flush();
    emit("setPreviewText", "ban", replaceAll);
    const staleInsert = listeners.get("insertText")!;
    const staleHide = listeners.get("sendKeyboardStatus")!;
    if (reason === "hide") emit("sendKeyboardStatus", 0);
    if (reason === "background") pad.onPageHide();
    if (reason === "disconnect") changeSession(1, "reconnecting");
    if (reason === "viewOnly") changeSession(1, "live", true);
    if (reason === "sid") changeSession(2);
    if (reason === "handle") changeSession(1, "live", false, 8);
    await flush();
    assert.equal(pad.imeActive, false, reason);
    assert.equal(pad.imePreview, "");
    assert.equal(listeners.size, 0);
    assert.deepEqual(calls, ["attach", "show", "detach"]);
    changeSession(3);
    pad.toggleIme();
    await flush();
    staleInsert("旧文字");
    staleHide(0);
    emit("insertText", "新文字");
    assert.deepEqual(events(), [{ type: "text", text: "新文字" }]);
  }
});

test("拉起失败回退原悬浮键盘，切回系统时清除未提交拼音", async () => {
  const { pad, ime, events, type, emit } = keyboard();
  pad.aboutToAppear();
  const attach = ime.attach;
  ime.attach = async () => { throw new Error("unavailable"); };
  pad.toggleIme();
  await flush();
  assert.equal(pad.padOpen, true);
  assert.equal(pad.imeActive, false);
  pad.toggleChinese();
  type("644");
  ime.attach = attach;
  pad.switchToSystemIme();
  await flush();
  assert.equal(pad.pinyin.keys, "");
  assert.equal(pad.padOpen, false);
  emit("insertText", "智能输入");
  pad.openFloatingPad("qwerty");
  await flush();
  assert.equal(pad.padLayout, "qwerty");
  assert.equal(pad.padOpen, true);
  assert.deepEqual(events(), [{ type: "text", text: "智能输入" }]);
});

test("系统输入法绑定中快速关闭再打开，旧请求先解绑，只有新请求显示键盘", async () => {
  const { pad, ime, calls, emit, events } = keyboard();
  pad.aboutToAppear();
  const attach = ime.attach;
  let finish = () => {};
  ime.attach = () => new Promise<void>(resolve => { finish = resolve; });
  pad.toggleIme();
  await flush();
  pad.closeIme();
  pad.toggleIme();
  ime.attach = attach;
  finish();
  await flush();
  assert.deepEqual(calls, ["detach", "attach", "show"]);
  emit("insertText", "一次");
  assert.deepEqual(events(), [{ type: "text", text: "一次" }]);
});

test("系统输入期间不转发原始字母，保留外接键盘的 Command 组合键", async () => {
  const { pad, emit, events } = keyboard();
  pad.aboutToAppear();
  pad.toggleIme();
  await flush();
  const key = (keyCode: number, type: number) => pad.forwardHardwareKey({ keyCode, type });
  assert.equal(key(2017, 0), false);
  emit("insertText", "a");
  assert.equal(key(2017, 1), false);
  for (const [keyCode, type] of [[2076, 0], [2049, 0], [2049, 1], [2076, 1]]) {
    assert.equal(key(keyCode, type), true);
  }
  assert.deepEqual(events().map((e: any) => e.text ?? e.code), ["a", "MetaLeft", "Tab", "Tab", "MetaLeft"]);
});

test("连续选词用临时上下文，移动远端光标、切窗口和收起键盘都会清空", async () => {
  const { pad, emit, selections, events } = keyboard();
  pad.aboutToAppear();
  pad.toggleIme();
  await flush();
  emit("insertText", "你好");
  assert.deepEqual(selections.at(-1), ["你好", 2, 2]);
  emit("setPreviewText", "sh", { start: 2, end: 2 });
  emit("moveCursor", 3);
  assert.equal(emit("getLeftTextOfCursor", 2), "好s");
  assert.equal(emit("getRightTextOfCursor", 1), "h");
  assert.equal(emit("getTextIndexAtCursor"), 3);
  emit("insertText", "世界");
  emit("deleteLeft", 1);
  assert.deepEqual(selections.at(-1), ["你好世", 3, 3]);
  assert.deepEqual(events().map((e: any) => e.text ?? e.code), ["你好", "世界", "Backspace", "Backspace"]);
  emit("moveCursor", 3);
  assert.equal(emit("getLeftTextOfCursor", 20), "");
  emit("insertText", "测试".repeat(50));
  assert.equal(emit("getTextIndexAtCursor"), 64);
  pad.sendMacSwitch("Tab");
  assert.equal(emit("getLeftTextOfCursor", 64), "");
  emit("insertText", "不要保留");
  pad.closeIme();
  pad.toggleIme();
  await flush();
  assert.equal(emit("getLeftTextOfCursor", 64), "");
});

test("系统同步光标抛错仍能提交选词", async () => {
  const { pad, ime, emit, events } = keyboard();
  pad.aboutToAppear();
  pad.toggleIme();
  await flush();
  ime.changeSelection = () => { throw new Error("detached"); };
  emit("setPreviewText", "zhongwen", replaceAll);
  emit("insertText", "中文");
  emit("finishTextPreview");
  assert.deepEqual(events(), [{ type: "text", text: "中文" }]);
});

test("横屏拖动和系统键盘高度变化后悬浮框留在屏幕内，浮动键盘可用零高度", () => {
  const { pad } = keyboard();
  Object.assign(pad, { viewWidth: 766, viewHeight: 360, imeBarX: 900, imeBarY: 500 });
  for (const height of [0, 190, 270, 0]) {
    pad.keyboardHeightVp = height;
    assert.ok(pad.imeLeft() >= 0 && pad.imeLeft() + pad.imeBarWidth() <= 766);
    assert.ok(pad.imeTop() >= 0 && pad.imeTop() + 70 <= 360 - height);
  }
  pad.viewWidth = 360;
  assert.ok(pad.imeLeft() + pad.imeBarWidth() <= 360);
});

test("鸿蒙点击切窗口和切应用分别完整按下、释放 Command 与重音符或 Tab", () => {
  const { pad, events } = keyboard();
  pad.aboutToAppear();
  for (const code of ["Backquote", "Tab", "Tab"]) pad.sendMacSwitch(code);
  assert.deepEqual(events(), ["Backquote", "Tab", "Tab"].flatMap(code => [
    { type: "key", code: "MetaLeft", down: true },
    { type: "key", code, down: true },
    { type: "key", code, down: false },
    { type: "key", code: "MetaLeft", down: false },
  ]));
});

test("切换目标前先提交九宫格待发字母，未完成的拼音不发往其他窗口", () => {
  const { pad, type, timers, events } = keyboard();
  pad.aboutToAppear();
  pad.onT9KeyPress({ id: "2", digit: "2", lower: ["a", "b", "c"] });
  pad.sendMacSwitch("Backquote");
  assert.equal(timers.size, 0);
  assert.deepEqual(events()[0], { type: "text", text: "a" });
  pad.toggleChinese();
  type("644");
  pad.sendMacSwitch("Tab");
  assert.equal(pad.pinyin.keys, "");
  assert.equal(events().length, 9);
});

test("非 Mac、只读、断线和终端会话均不发送 Mac 切换组合键", () => {
  const { pad, events } = keyboard();
  for (const patch of [{ platform: "windows" }, { platform: "linux" }, { viewOnly: true },
    { phase: "reconnecting" }, { kind: "terminal" }]) {
    pad.session = { platform: "mac", kind: "desktop", phase: "live", viewOnly: false, ...patch };
    pad.sendMacSwitch("Tab");
    pad.sendMacSwitch("Backquote");
  }
  assert.deepEqual(events(), []);
});

test("外接键盘转发左右 Command、重音符和 Tab，焦点移走时松开仍按住的键", () => {
  const { pad, events } = keyboard();
  pad.aboutToAppear();
  const key = (keyCode: number, type: number) => pad.forwardHardwareKey({ keyCode, type });
  assert.equal(key(9999, 0), false);
  for (const [meta, target] of [[2076, 2056], [2077, 2049]]) {
    assert.equal(key(meta, 0), true);
    assert.equal(key(target, 0), true);
    assert.equal(key(target, 1), true);
    assert.equal(key(meta, 1), true);
  }
  pad.releaseHardwareKeys();
  key(2076, 0);
  pad.releaseHardwareKeys();
  pad.releaseHardwareKeys();
  pad.session.viewOnly = true;
  assert.equal(key(2049, 0), false);
  assert.deepEqual(events().map((e: any) => [e.code, e.down]), [
    ["MetaLeft", true], ["Backquote", true], ["Backquote", false], ["MetaLeft", false],
    ["MetaRight", true], ["Tab", true], ["Tab", false], ["MetaRight", false],
    ["MetaLeft", true], ["MetaLeft", false],
  ]);
});

test("屏幕按钮复用外接键盘按住的 Command，切换连接后不向新会话补发抬键", () => {
  const { pad, events, changeSession } = keyboard();
  pad.aboutToAppear();
  pad.forwardHardwareKey({ keyCode: 2077, type: 0 });
  pad.sendMacSwitch("Tab");
  pad.sendMacSwitch("Backquote");
  changeSession(2);
  pad.releaseHardwareKeys();
  pad.forwardHardwareKey({ keyCode: 2077, type: 1 });
  assert.deepEqual(events().map((e: any) => [e.code, e.down]), [
    ["MetaRight", true], ["Tab", true], ["Tab", false], ["Backquote", true], ["Backquote", false],
  ]);
});

test("鸿蒙 26 键拼音只发送选中的中文，空格和回车选词不多发按键", () => {
  const { pad, type, timers, events } = keyboard();
  pad.togglePadLayout();
  pad.toggleChinese();
  type("nihao");
  assert.deepEqual(events(), []);
  assert.equal(timers.size, 0);
  pad.handlePadSpace();
  type("zhongwen");
  pad.handlePadEnter();
  type("。");
  assert.deepEqual(events(), [
    { type: "text", text: "你好" }, { type: "text", text: "中文" }, { type: "text", text: "。" },
  ]);
  pad.handlePadEnter();
  assert.deepEqual(events().slice(-2).map((e: any) => e.code), ["Enter", "Enter"]);
});

test("鸿蒙九宫格使用拼音数字串，支持重复键和连续短语", () => {
  const { pad, type, timers, events } = keyboard();
  pad.toggleChinese();
  type("64426"); // ni hao
  assert.equal(timers.size, 0);
  assert.deepEqual(events(), []);
  pad.handlePadSpace();
  type("94664936"); // zhong wen
  pad.handlePadEnter();
  assert.deepEqual(events().map((e: any) => e.text), ["你好", "中文"]);
});

test("选字后保留未消费的拼音，退格优先改本地，换布局和收起都不提交半成品", () => {
  const { pad, type, events } = keyboard();
  pad.toggleChinese();
  pad.togglePadLayout();
  type("nihaox");
  pad.handlePadBackspace();
  const ni = pad.pinyin.pages.flat().find((c: any) => c.text === "你");
  assert.ok(ni);
  pad.pickPinyin(ni);
  assert.equal(pad.pinyin.keys, "hao");
  pad.handlePadSpace();
  type("zh");
  pad.handlePadEnter();
  pad.togglePadLayout();
  assert.equal(pad.pinyin.keys, "");
  type("64");
  pad.closeFloatingPad();
  assert.equal(pad.pinyin.keys, "");
  assert.deepEqual(events().map((e: any) => e.text), ["你", "好"]);
  pad.handlePadBackspace();
  assert.deepEqual(events().slice(-2).map((e: any) => e.code), ["Backspace", "Backspace"]);
});

test("候选可以翻页，ü 用 v，切回数字和英文后保持原有键盘行为", () => {
  const { pad, type, events } = keyboard();
  pad.togglePadLayout();
  pad.toggleChinese();
  type("shi");
  assert.ok(pad.pinyin.pages.length > 1);
  const second = pad.pinyin.pages[1][0];
  pad.candidatePage = 1;
  pad.handlePadSpace();
  assert.equal(pad.candidatePage, 0);
  type("nv");
  const woman = pad.pinyin.pages.flat().find((c: any) => c.text === "女");
  assert.ok(woman);
  pad.pickPinyin(woman);
  pad.toggleNumbers();
  pad.sendPadDirectChar("7");
  pad.toggleNumbers();
  type("han");
  pad.toggleChinese();
  type("a");
  assert.deepEqual(events().map((e: any) => e.text), [second.text, "女", "7", "a"]);
});

test("英文九宫格仍按多击轮选，切到中文后计时器不会重复发字", () => {
  const { pad, timers, events } = keyboard();
  const key = { id: "2", digit: "2", lower: ["a", "b", "c"] };
  pad.onT9KeyPress(key);
  pad.onT9KeyPress(key);
  assert.equal(timers.size, 1);
  pad.toggleChinese();
  assert.equal(timers.size, 0);
  assert.deepEqual(events(), [{ type: "text", text: "b" }]);
});

test("断线、换会话或切到后台均丢弃未提交拼音和过期的候选点击", () => {
  const { pad, type, changeSession, events } = keyboard();
  pad.aboutToAppear();
  pad.toggleChinese();
  type("64426");
  const stale = pad.pinyin.pages[0][0];
  changeSession(1);
  assert.equal(pad.pinyin.keys, "64426");
  changeSession(2);
  assert.equal(pad.pinyin.keys, "");
  pad.pickPinyin(stale);
  type("94664");
  changeSession(2, "reconnecting");
  assert.equal(pad.pinyin.keys, "");
  changeSession(3);
  type("642");
  pad.onPageHide();
  assert.equal(pad.pinyin.keys, "");
  assert.deepEqual(events(), []);
});

test("九宫格同码候选交替显示，中文标点随完整词提交，未完成的拼音不外发", () => {
  const { pad, type, events } = keyboard();
  pad.toggleChinese();
  type("64");
  assert.ok(pad.pinyin.pages[0].some((c: any) => c.text === "你"));
  assert.ok(pad.pinyin.pages[0].some((c: any) => c.text === "米"));
  type("4261");
  type("744543*");
  pad.togglePadLayout();
  type("zh，");
  assert.equal(pad.pinyin.keys, "zh");
  assert.deepEqual(events().map((e: any) => e.text), ["你好，", "世界。"]);
});

test("离线字表中的每个汉字和词组都能用全拼与九宫格选中", () => {
  const { pad } = keyboard();
  const digits = "22233344455566677778889999";
  for (const name of ["PinyinData", "PinyinPhrases"]) {
    const rows = source("utils/" + name).matchAll(/'([a-z]+) ([\u4e00-\u9fff]+)'/g);
    let count = 0;
    for (const [, spelling, text] of rows) {
      const number = [...spelling].map((letter) => digits[letter.charCodeAt(0) - 97]).join("");
      const words = name === "PinyinData" ? [...text] : [text];
      count += words.length;
      for (const keys of [spelling, number]) {
        pad.updatePinyin(keys);
        const found = new Set(pad.pinyin.pages.flat()
          .filter((c: any) => c.spelling.length === keys.length).map((c: any) => c.text));
        for (const word of words) assert.ok(found.has(word), keys + " → " + word);
      }
    }
    assert.ok(count >= (name === "PinyinData" ? 6763 : 400));
  }
});
