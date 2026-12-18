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

function keyboard() {
  const page = source("pages/RemoteDesktopPage").split(/^  (?:@Builder|build\(\) \{)/m)[0]
    .replace("@Entry\n@Component\nstruct ", "class ").replaceAll("@State ", "");
  const parts = ["utils/InputProtocol", "utils/PinyinData", "utils/PinyinPhrases", "utils/Pinyin"]
    .map(source);
  const code = stripTypeScriptTypes([...parts, page, "}", "new RemoteDesktopPage()"].join("\n"));
  const sent: any[] = [];
  const timers = new Map<number, () => void>();
  let notify = () => {};
  let session = { handle: 7, sid: 1, kind: "desktop", phase: "live", platform: "mac", viewOnly: false };
  const pad = runInNewContext(code, {
    AirhandController: { get: () => ({
      sendInput: (events: any[]) => sent.push(...events),
      getSession: () => session,
      subscribe: (cb: () => void) => { notify = cb; },
      getContext: () => null,
    }) },
    XComponentController: class {},
    inputMethod: { getController: () => ({}) },
    KeyCode: { KEYCODE_TAB: 2049, KEYCODE_GRAVE: 2056, KEYCODE_META_LEFT: 2076, KEYCODE_META_RIGHT: 2077 },
    KeyType: { Down: 0, Up: 1 },
    setTimeout: (cb: () => void) => { timers.set(1, cb); return 1; },
    clearTimeout: (id: number) => timers.delete(id),
  });
  const type = (keys: string) => {
    for (const k of keys) {
      if (/[0-9*#]/.test(k)) pad.onT9KeyPress({ id: k, digit: k });
      else pad.sendPadDirectChar(k);
    }
  };
  const changeSession = (sid: number, phase = "live") => {
    session = { ...session, sid, phase };
    notify();
  };
  return { pad, type, timers, changeSession, events: () => JSON.parse(JSON.stringify(sent)) };
}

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
