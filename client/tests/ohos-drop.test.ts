// 执行真实 ArkTS 文件提取和落点事件，替换系统文件句柄、设备和网络。
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

function code(path: string) {
  return readFileSync(new URL("../../ohos/entry/src/main/ets/" + path + ".ets", import.meta.url), "utf8")
    .replace(/^import[\s\S]*?from '[^']+';\r?\n/gm, "").replace(/^export /gm, "");
}

function setup(platform = "windows") {
  const page = code("pages/RemoteDesktopPage").split(/^  (?:@Builder|build\(\) \{)/m)[0]
    .replace("@Entry\n@Component\nstruct ", "class ").replaceAll("@State ", "");
  const js = stripTypeScriptTypes([code("utils/InputProtocol"), code("utils/FileDrop"), page,
    "}", "new RemoteDesktopPage()"].join("\n"));
  const sess = { kind: "desktop", handle: 3, sid: 4, phase: "live", platform, viewOnly: false, mouseLocked: false,
    videoWidth: 800, videoHeight: 400, hello: { current: 0 } };
  const opened: string[] = [], closed: number[] = [], inputs: any[] = [], offers: any[] = [], notices: string[] = [];
  let ready: (ok: boolean) => void = () => {};
  let afterClick: () => void = () => {};
  const ctl = {
    getSession: () => sess,
    dropFiles: (handle: number, sid: number, files: any[]) => {
      offers.push(JSON.parse(JSON.stringify({ handle, sid, files })));
      return new Promise<boolean>((resolve) => { ready = resolve; });
    },
    sendInput: (events: any[]) => inputs.push(...JSON.parse(JSON.stringify(events))),
    moveLocalCursor() {},
  };
  const pad = runInNewContext(js, {
    AirhandController: { get: () => ctl }, XComponentController: class {}, PinyinComposition: class {},
    inputMethod: { getController: () => ({}) }, DragResult: { DRAG_FAILED: 1, DRAG_SUCCESSFUL: 0, DROP_DISABLED: 4, DROP_ENABLED: 3 },
    DragBehavior: { COPY: 0 }, setTimeout: (callback: () => void) => { afterClick = callback; },
    uniformTypeDescriptor: { UniformDataType: { FILE_URI: "fileUri", FILE: "file", IMAGE: "img", VIDEO: "video", AUDIO: "audio" } },
    fileUri: { FileUri: class { name: string; constructor(uri: string) { this.name = decodeURIComponent(uri.split("/").pop()!); } } },
    fs: {
      OpenMode: { READ_ONLY: 0 },
      openSync: (uri: string) => ({ fd: opened.push(uri) }),
      statSync: (fd: number) => ({ isFile: () => !opened[fd - 1].endsWith("/folder") }),
      closeSync: (file: any) => closed.push(file.fd),
    },
  });
  Object.assign(pad, { surfaceLoaded: true, session: sess, viewWidth: 800, viewHeight: 600, scaleMode: "fit",
    rootOffsetX: 12, rootOffsetY: 28, dropNotice: (msg: string) => notices.push(msg) });
  const event = (uris: string[], x = 200, y = 300) => ({
    result: -1, dragBehavior: -1,
    getWindowX: () => x, getWindowY: () => y,
    setResult(value: number) { this.result = value; },
    getData: () => ({ getRecords: () => uris.map(uri => ({
      getTypes: () => [uri.endsWith(".jpg") ? "img" : "fileUri"],
      imageUri: uri, getEntry: () => ({ oriUri: uri }),
    })) }),
  });
  return { pad, event, sess, opened, closed, offers, inputs, notices,
    confirm: async (ok = true) => { ready(ok); await new Promise<void>(r => setImmediate(r)); },
    paste: () => afterClick(),
  };
}

test("鸿蒙拖文件和图片一次公告，等回执后定位点击，再使用目标系统的粘贴键", async () => {
  for (const platform of ["mac", "windows", "linux"]) {
    const h = setup(platform);
    const e = h.event(["file://docs/files/%E4%B8%AD.txt", "file://media/Photo/2.jpg"]);
    h.pad.dragOver(e);
    assert.equal(h.pad.dropHover, true);
    const done = h.pad.dropOnDesktop(e);
    assert.equal(e.result, 0, h.notices.join(", "));
    assert.equal(e.dragBehavior, 0);
    assert.deepEqual(h.offers, [{ handle: 3, sid: 4, files: [{ name: "中.txt", fd: 1 }, { name: "2.jpg", fd: 2 }] }]);
    assert.equal(h.inputs.length, 0);
    await h.confirm();
    assert.deepEqual(h.inputs, [{ type: "mouseMove", x: 0.25, y: 0.5 },
      { type: "mouseButton", button: "left", down: true }, { type: "mouseButton", button: "left", down: false }]);
    h.paste();
    await done;
    const mod = platform === "mac" ? "MetaLeft" : "ControlLeft";
    assert.deepEqual(h.inputs.slice(3).map(e => [e.code, e.down]), [[mod, true], ["KeyV", true], ["KeyV", false], [mod, false]]);
    assert.deepEqual(h.closed, [1, 2]);
    assert.equal(h.pad.dropBusy, false);
  }
});

test("鸿蒙拖放拒绝黑边、仅观看、非文件、非法来源和同名文件，部分打开后也释放全部句柄", async () => {
  const h = setup();
  const uri = "file://docs/a.txt";
  for (const uris of [[], [uri, "file://docs/folder"], [uri, "file://docs/other/a.txt"],
    ["file:///data/secret"], ["file://app.airhand.air/data/file"], ["file://docs/%2E%2E"], ["https://example.org/a"]]) {
    const e = h.event(uris);
    await h.pad.dropOnDesktop(e);
    assert.equal(e.result, 1);
  }
  await h.pad.dropOnDesktop(h.event([uri], 40, 40));
  h.sess.viewOnly = true;
  await h.pad.dropOnDesktop(h.event([uri]));
  assert.equal(h.offers.length, 0);
  assert.equal(h.opened.length, 3, h.notices.join(", "));
  assert.deepEqual(h.closed, [1, 2, 3]);
});

test("未确认、切换会话、切屏、切后台或只读后不会产生过期的点击或粘贴", async () => {
  for (const why of ["failed", "sid", "display", "hide", "readonly", "after-click"]) {
    const h = setup();
    const done = h.pad.dropOnDesktop(h.event(["file://docs/foo"]));
    if (why === "sid") h.sess.sid++;
    if (why === "display") h.sess.hello.current++;
    if (why === "hide") h.pad.onPageHide();
    if (why === "readonly") h.sess.viewOnly = true;
    await h.confirm(why !== "failed");
    if (why === "after-click") h.pad.onPageHide();
    h.paste();
    await done;
    assert.equal(h.inputs.length, why === "after-click" ? 3 : 0);
    assert.deepEqual(h.closed, [1]);
  }
});
