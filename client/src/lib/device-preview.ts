import { useEffect, useSyncExternalStore } from "react";
import { api, type SavedDevice } from "./api";
import { canvasPreview, PreviewCache, previewKey } from "./preview-cache";
import type { RemoteSession } from "./session";
import { store, useStore } from "./store";

const previews = new PreviewCache(api.previews);
const captured = new WeakSet<RemoteSession>();

export function useDevicePreview(device: SavedDevice) {
  const key = previewKey(device);
  useEffect(() => { if (key) void previews.load(key); }, [key]);
  return useSyncExternalStore(previews.subscribe, () => previews.get(key));
}

export function clearDevicePreview(device: SavedDevice) {
  const key = previewKey(device);
  if (!key) return;
  for (const s of store.get().sessions) {
    if (s.kind === "desktop" && previewKey(s) === key) captured.add(s);
  }
  void previews.clear(key);
}

/** 只在记录真正消失或换了主机身份时清理。切换服务器、搜索、排序不会删除图片。 */
export function watchPreviewHistory() {
  let previous = store.get().devices;
  return store.subscribe(() => {
    const current = store.get().devices;
    if (previous === current) return;
    const before = previous;
    previous = current;
    const keep = new Set(current.map(previewKey));
    for (const d of before) {
      const key = previewKey(d);
      if (key && !keep.has(key)) void previews.clear(key, true);
    }
  });
}

export async function saveDevicePreview(s: RemoteSession) {
  const key = previewKey(s);
  const sid = s.sid;
  const allowed = () => key && s.sid === sid && previewKey(s) === key && !document.hidden &&
    store.get().view === s.id && store.get().devices.some((d) => previewKey(d) === key);
  if (!key || !allowed()) return false;
  const source = s.previewSource();
  if (!source) return false;
  try {
    const saved = await previews.capture(key, async () => {
      const jpeg = "ch" in source ? await api.previews?.metal(source.ch, source.generation) : canvasPreview(source);
      const now = s.previewSource();
      if (!jpeg || !allowed() || !now) return null;
      if ("ch" in source ? !("ch" in now) || source.ch !== now.ch || source.generation !== now.generation : now !== source) return null;
      return jpeg;
    });
    if (saved) captured.add(s);
    return saved;
  } catch {
    return false;
  }
}

/** 每次打开已保存的桌面只自动拍一张。在前台等待首帧，绝不在历史页主动发起会话。 */
export function useSessionPreview(s: RemoteSession) {
  const key = previewKey(s);
  const remembered = useStore((st) => !!key && st.devices.some((d) => previewKey(d) === key));
  const auto = useStore((st) => st.history.autoSnapshot);
  const available = api.kind === "desktop" && remembered && (s.mode === "desktop" || s.mode === "viewOnly") &&
    s.state === "live" && !s.privacyWanted && !s.windowsSession?.signIn;
  useEffect(() => {
    if (!available || !auto || captured.has(s)) return;
    let stopped = false;
    let attempts = 0;
    const take = async () => {
      if (stopped || captured.has(s)) return;
      if (!await saveDevicePreview(s) && !stopped && ++attempts < 5) timer = window.setTimeout(take, 1500);
    };
    let timer = window.setTimeout(take, 1800);
    return () => { stopped = true; window.clearTimeout(timer); };
  }, [available, auto, s, key, s.sid]);
  return available;
}
