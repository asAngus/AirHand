import type { UpdateDesktop, Updates } from "./api";
import type { openSession } from "./actions";
import type { store } from "./store";

type Source = Pick<typeof store, "get" | "subscribe">;
type State = ReturnType<Source["get"]>;
type Bridge = NonNullable<Updates["resume"]>;

/** 只交接仍在观看或操作的已保存桌面。关闭、被踢出或切到仅观看时立即更新。 */
export function updateDesktops(st: State): UpdateDesktop[] {
  if (!st.devicesSaved || st.devicesSaveFailed) return [];
  const result: UpdateDesktop[] = [];
  for (const s of st.sessions) {
    if (s.kind !== "desktop" || s.state !== "live" || s.sid === null ||
        (s.mode !== "desktop" && s.mode !== "viewOnly") || !s.hostKey) continue;
    const d = st.devices.find((d) => d.server === s.server && d.code === s.code && d.hostKey === s.hostKey);
    if (!d?.resume?.length || !Number.isSafeInteger(d.lastUsed) || d.lastUsed < 1000) continue;
    // devices.rs 的 from_millis 写入 TOML 时只保留整秒，交接单也采用磁盘上的精度。
    const lastUsed = Math.floor(d.lastUsed / 1000) * 1000;
    result.push({ server: s.server, hostKey: s.hostKey, lastUsed, viewOnly: s.mode === "viewOnly" });
  }
  return result;
}

export function watchUpdateDesktops(source: Source, bridge: Bridge) {
  let sessions: State["sessions"] | undefined;
  let off: (() => void)[] = [];
  let last = "";
  let stopped = false;
  let writing = Promise.resolve();
  const sync = () => {
    const st = source.get();
    if (sessions !== st.sessions) {
      for (const unsubscribe of off) unsubscribe();
      sessions = st.sessions;
      off = sessions.flatMap((s) => s.kind === "desktop" ? [s.subscribe(sync)] : []);
    }
    const desktops = updateDesktops(st);
    const key = JSON.stringify(desktops);
    if (key === last) return;
    last = key;
    // 旧的异步写入不得在关闭或降为只读之后覆盖新快照。
    writing = writing.then(() => {
      if (!stopped) return bridge.snapshot(desktops);
    }).catch(() => { if (last === key) last = ""; });
  };
  const unsubscribe = source.subscribe(sync);
  sync();
  return () => {
    stopped = true;
    unsubscribe();
    for (const remove of off) remove();
  };
}

/** 设备和中转配置加载完成后只取一次。逐个打开，沿用原有握手和等待上线逻辑。 */
export async function resumeAfterUpdate(source: Source, bridge: Bridge, open: typeof openSession, signal: AbortSignal) {
  const targets = await bridge.take();
  let opened = 0;
  for (const target of targets) {
    const st = source.get();
    if (signal.aborted || !st.devicesSaved || st.devicesSaveFailed || st.savingServers || st.confirm ||
        st.draft.busy || st.draft.code || st.draft.pairing || st.draft.error ||
        st.sessions.length !== opened || st.view !== (st.sessions.at(-1)?.id ?? "home")) break;
    if (!target.hostKey || typeof target.viewOnly !== "boolean" || !Number.isSafeInteger(target.lastUsed) ||
        target.lastUsed <= 0 || !st.servers.some((r) => r.server === target.server)) continue;
    const matches = st.devices.filter((d) => d.server === target.server && d.hostKey === target.hostKey &&
      d.lastUsed === target.lastUsed);
    if (matches.length !== 1) continue;
    const d = matches[0];
    if (!d.resume?.length || !d.quality || st.sessions.some((s) => s.server === d.server && s.code === d.code)) continue;
    await open(d.code, d.quality, { server: d.server, mode: target.viewOnly ? "viewOnly" : "desktop", resumeOnly: true });
    opened++;
  }
}
