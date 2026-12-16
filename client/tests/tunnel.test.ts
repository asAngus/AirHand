import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { test } from "node:test";
import { runInNewContext } from "node:vm";
import { ConnectionAttempt } from "../src/lib/connection-attempt.ts";

// 和 session.test.ts 一样，模拟控制台的回复与事件，不打开实际端口。
function harness() {
  const source = readFileSync(new URL("../src/lib/tunnel.ts", import.meta.url), "utf8")
    .replace(/^import[\s\S]*?from "[^"]+";\r?\n/gm, "");
  const js = stripTypeScriptTypes(source).replace(/\bexport\s+/g, "") + "\nTunnelSession";
  const TunnelSession = runInNewContext(js, {
    performance, clearTimeout, ConnectionAttempt, store: { get: () => ({ route: "relayOnly" }) },
    toProblem: (error: unknown) => error,
  });
  const calls: unknown[] = [];
  const reply = Promise.withResolvers<{ sid: number }>();
  let event: (value: unknown) => void;
  const link = {
    connect(code: string, opts: any, _view: null, onEvent: typeof event) {
      event = onEvent;
      calls.push(["connect", code, opts.server, opts.route, opts.rememberPairing]);
      return reply.promise;
    },
    async command(c: any) { calls.push([c.cmd, c.sid]); },
    async tunnelAdd(sid: number) { calls.push(["add", sid]); return { id: 3, localPort: 12345 }; },
    async tunnelRemove(sid: number, id: number) { calls.push(["remove", sid, id]); },
  };
  const session = new TunnelSession({ server: "b:4433", link }, "123456");
  return { session, calls, reply: () => reply.resolve({ sid: 7 }), event: (e: unknown) => event(e) };
}

test("端口映射从连接到关闭都走选中服务器的通道", async () => {
  const h = harness();
  const pending = h.session.open();
  h.reply();
  await pending;
  await h.session.addRule({ localPort: 0, remotePort: 12345 });
  await h.session.removeRule(h.session.desired[0].key);
  h.session.dispose();
  assert.deepEqual(h.calls, [
    ["connect", "123456", "b:4433", "relayOnly", false], ["add", 7], ["remove", 7, 3], ["disconnect", 7],
  ]);
});

test("先收到关闭事件或关闭标签时，迟到的连接回复只能断开自己的会话", async () => {
  for (const dispose of [false, true]) {
    const h = harness();
    const pending = h.session.open();
    if (dispose) h.session.dispose();
    else h.event({ type: "closed", reason: { kind: "codeChanged" }, retry: false });
    h.reply();
    await pending;
    assert.equal(h.session.state, "closed");
    assert.equal(h.session.sid, null);
    if (!dispose) assert.equal(h.session.closedReason.kind, "codeChanged");
    assert.deepEqual(h.calls.at(-1), ["disconnect", 7]);
  }
});
