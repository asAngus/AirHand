// 执行鸿蒙页面里的真实快捷键和剪贴板逻辑，替换系统剪贴板与远程控制器。
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

function code(path: string) {
  return readFileSync(new URL("../../ohos/entry/src/main/ets/" + path + ".ets", import.meta.url), "utf8")
    .replace(/^import[\s\S]*?from '[^']+';\r?\n/gm, "").replace(/^export /gm, "");
}

function setup(platform = "windows", text = "手机文字") {
  const page = code("pages/RemoteDesktopPage").split(/^  (?:@Builder|build\(\) \{)/m)[0]
    .replace("@Entry\n@Component\nstruct ", "class ").replaceAll("@State ", "");
  const js = stripTypeScriptTypes([code("utils/InputProtocol"), page, "}", "new RemoteDesktopPage()"].join("\n"));
  const sess = { kind: "desktop", handle: 3, sid: 4, phase: "live", platform, viewOnly: false };
  const inputs: any[] = [], clips: string[] = [], notices: string[] = [];
  let readClipboard = Promise.resolve({ getPrimaryText: () => text });
  const ctl = {
    getSession: () => sess,
    sendInput: (events: any[]) => inputs.push(...JSON.parse(JSON.stringify(events))),
    sendClipboardText: (value: string) => clips.push(value),
  };
  const pad = runInNewContext(js, {
    AirhandController: { get: () => ctl }, XComponentController: class {}, PinyinComposition: class {},
    inputMethod: { getController: () => ({}) },
    pasteboard: { getSystemPasteboard: () => ({ getData: () => readClipboard }) },
    promptAction: { showToast: ({ message }: { message: string }) => notices.push(message) },
  });
  Object.assign(pad, { session: sess });
  return { pad, sess, inputs, clips, notices,
    clipboard: (next: Promise<any>) => { readClipboard = next; },
  };
}

function chord(modifier: string, key: string) {
  return [[modifier, true], [key, true], [key, false], [modifier, false]];
}

test("鸿蒙快捷条按远端系统发送 Ctrl 或 Command 复制粘贴", () => {
  for (const platform of ["windows", "linux", "mac"]) {
    const h = setup(platform);
    const modifier = platform === "mac" ? "MetaLeft" : "ControlLeft";
    assert.equal(h.pad.shortcutLabel("C"), platform === "mac" ? "Cmd+C" : "Ctrl+C");
    h.pad.copyRemoteSelection();
    h.pad.pasteRemoteClipboard();
    assert.deepEqual(h.inputs.map(e => [e.code, e.down]), [...chord(modifier, "KeyC"), ...chord(modifier, "KeyV")]);
  }
});

test("粘贴手机文字先同步远端剪贴板，再发送目标系统粘贴键", async () => {
  for (const platform of ["windows", "mac"]) {
    const h = setup(platform, "中文 clipboard");
    h.pad.pastePhoneClipboard();
    await new Promise<void>(resolve => setImmediate(resolve));
    assert.deepEqual(h.clips, ["中文 clipboard"]);
    const modifier = platform === "mac" ? "MetaLeft" : "ControlLeft";
    assert.deepEqual(h.inputs.map(e => [e.code, e.down]), chord(modifier, "KeyV"));
    assert.equal(h.inputs.some(e => e.type === "text"), false);
  }
});

test("只读、空剪贴板和读取期间切换会话不会发送过期复制粘贴", async () => {
  const readonly = setup();
  readonly.sess.viewOnly = true;
  readonly.pad.copyRemoteSelection();
  readonly.pad.pasteRemoteClipboard();
  readonly.pad.pastePhoneClipboard();
  assert.equal(readonly.inputs.length, 0);
  assert.equal(readonly.clips.length, 0);

  const empty = setup("windows", "");
  empty.pad.pastePhoneClipboard();
  await new Promise<void>(resolve => setImmediate(resolve));
  assert.equal(empty.inputs.length, 0);
  assert.equal(empty.clips.length, 0);
  assert.match(empty.notices.at(-1) ?? "", /文件请拖到远程画面/);

  const changed = setup();
  let resolveRead: (value: any) => void = () => {};
  changed.clipboard(new Promise(resolve => { resolveRead = resolve; }));
  changed.pad.pastePhoneClipboard();
  changed.sess.sid++;
  resolveRead({ getPrimaryText: () => "旧会话内容" });
  await new Promise<void>(resolve => setImmediate(resolve));
  assert.equal(changed.inputs.length, 0);
  assert.equal(changed.clips.length, 0);
});
