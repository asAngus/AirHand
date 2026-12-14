// 跨组件的操作：连接、我的设备、重新打开关闭的会话、关闭窗口（先确认）、对本机的操作、全屏。
import { api, toProblem, type HostAction, type QualitySettings, type SavedDevice } from "./api";
import * as devices from "./devices";
import { OS } from "./platform";
import { RemoteSession } from "./session";
import { emptyDraft, isDesktop, store, type Session } from "./store";
import type { TerminalSession } from "./terminal";
import type { TunnelSession } from "./tunnel";

export { fmtCode } from "./devices";

/** 主页上正在连的会话（点"取消"就放弃） */
let pending: Session | null = null;

/**
 * 怎么连：配对码（对方要求配对时；对方的身份变了、用户确认是重装之后也是重新配对，
 * 配对码认的就是对方，记着的旧公钥不作数，见 airhand_proto::handshake 的"身份"）
 */
export interface OpenOptions {
  pairing?: string | null;
  server?: string | null;
  privacy?: boolean;
  rememberPairing?: boolean;
}

function findSavedDevice(devicesList: SavedDevice[], code: string, server?: string | null): SavedDevice | undefined {
  const target = server?.trim() || null;
  return (
    (target ? devicesList.find((d) => d.code === code && (d.server ?? null) === target) : undefined) ??
    devicesList.find((d) => d.code === code)
  );
}

/**
 * 连接控制码为 `code` 的电脑，在主页上显示进度和错误，连上后打开一个会话标签。
 * 已经有这台电脑的标签：切过去（断开了就重新连接）。
 */
export async function openSession(code: string, settings: QualitySettings, opts: OpenOptions = {}): Promise<void> {
  const st = store.get();
  const saved = findSavedDevice(st.devices, code, opts.server ?? st.draft.server);
  const server =
    opts.server ??
    st.draft.server ??
    saved?.server ??
    st.servers.find((s) => s.state.state === "connected")?.server ??
    null;
  const dup = st.sessions
    .filter(isDesktop)
    .find((s) => s.code === code && (!server || !s.server || s.server === server));
  const rememberPairing = opts.rememberPairing ?? !!saved;
  if (dup) {
    store.setView(dup.id);
    if (dup.state === "closed") {
      if (opts.pairing) dup.pairWith(opts.pairing, rememberPairing);
      else dup.reconnect();
    }
    return;
  }
  if (st.draft.busy) return;
  if (st.view !== "home") store.setView("home");
  const initialPrivacy = opts.privacy ?? saved?.privacy ?? false;
  store.patchDraft({ digits: code.split(""), busy: true, error: null, terminal: false, server, privacy: initialPrivacy });
  const s = new RemoteSession(code, settings, saved, opts.pairing, server, initialPrivacy, rememberPairing);
  pending = s;
  try {
    await s.open();
    if (pending !== s) {
      // 等待期间取消了
      s.dispose();
      return;
    }
    store.add(s);
    const shouldRemember = (sess: RemoteSession) =>
      sess.rememberPairing || !!findSavedDevice(store.get().devices, sess.code, sess.server);
    // 只有勾选保存配对（或已在我的设备中）才记入本地，之后每次重连、改画质也更新
    if (s.sid !== null && shouldRemember(s)) rememberSession(s);
    s.onConnected = (sess) => {
      if (shouldRemember(sess)) rememberSession(sess);
    };
    s.onSettingsChange = rememberQuality;
    s.onInputSettingsChange = rememberInputSettings;
    s.onPrivacyChange = rememberPrivacy;
  } catch (e) {
    s.dispose();
    if (pending === s) store.patchDraft({ busy: false, error: toProblem(e) });
  } finally {
    if (pending === s) pending = null;
  }
}

async function openLightSession<T extends TerminalSession | TunnelSession>(
  kind: "terminal" | "tunnel",
  code: string,
  opts: OpenOptions,
  create: (
    saved: SavedDevice | undefined,
    server: string | null,
    rememberPairing: boolean,
  ) => Promise<T>,
): Promise<void> {
  const st = store.get();
  if (st.draft.busy) return;
  if (st.view !== "home") store.setView("home");
  const saved = findSavedDevice(st.devices, code, opts.server ?? st.draft.server);
  const server =
    opts.server ??
    st.draft.server ??
    saved?.server ??
    st.servers.find((srv) => srv.state.state === "connected")?.server ??
    null;
  const rememberPairing = opts.rememberPairing ?? !!saved;
  store.patchDraft({
    digits: code.split(""),
    busy: true,
    error: null,
    terminal: kind === "terminal",
    tunnel: kind === "tunnel",
    server,
  });
  let s: T;
  try {
    s = await create(saved, server, rememberPairing);
  } catch (e) {
    store.patchDraft({ busy: false, error: toProblem(e) });
    return;
  }
  pending = s;
  try {
    await s.open();
    if (pending !== s) {
      s.dispose();
      return;
    }
    store.add(s);
    const shouldRemember = (sess: T) =>
      sess.rememberPairing || !!findSavedDevice(store.get().devices, sess.code, sess.server);
    if (s.sid !== null && shouldRemember(s)) rememberLightSession(s);
    s.onConnected = () => {
      if (shouldRemember(s)) rememberLightSession(s);
    };
  } catch (e) {
    s.dispose();
    if (pending === s) store.patchDraft({ busy: false, error: toProblem(e) });
  } finally {
    if (pending === s) pending = null;
  }
}

/**
 * 在控制码为 `code` 的电脑上开一个远程终端（不传画面，见 terminal.ts），在主页上显示进度和错误，连上后打开一个终端标签。
 * 同一台电脑可以开好几个终端（每个标签一个）
 */
export async function openTerminal(code: string, opts: OpenOptions = {}): Promise<void> {
  return openLightSession("terminal", code, opts, async (saved, server, rememberPairing) => {
    const { TerminalSession } = await import("./terminal");
    return new TerminalSession(code, saved, opts.pairing, server, rememberPairing);
  });
}

/**
 * 打开到控制码为 `code` 的电脑的端口映射标签（不传画面，见 tunnel.ts）。
 */
export async function openTunnel(code: string, opts: OpenOptions = {}): Promise<void> {
  if (!api.tunnelAdd) return;
  return openLightSession("tunnel", code, opts, async (saved, server, rememberPairing) => {
    const { TunnelSession } = await import("./tunnel");
    return new TunnelSession(code, saved, opts.pairing, server, rememberPairing);
  });
}

/** 放弃主页上正在进行的连接 */
export function cancelConnect() {
  if (!pending) return;
  pending = null;
  store.patchDraft({ busy: false, error: null });
}

/** 关闭标签：会话标签 = 断开连接（主页、多屏总览不能关） */
export function closeTab(view: string) {
  if (view === "settings") store.closeSettings();
  else if (view !== "home" && view !== "grid") store.remove(view);
}

/** 重新打开最近关闭的会话（Ctrl+Shift+T） */
export function reopenLast() {
  const r = store.get().recent[0];
  if (!r) return;
  if (r.settings) void openSession(r.code, r.settings, { server: r.server ?? null });
  else if (r.kind === "tunnel") void openTunnel(r.code, { server: r.server ?? null });
  else void openTerminal(r.code, { server: r.server ?? null });
}

// ── 本机 ──

/** 对本机（被控端）和 Airhand 本身的操作（桌面版） */
export function hostAction(action: HostAction) {
  void api.host?.run(action).catch((e) => console.warn("the action failed", action, e));
}

// ── 我的设备 ──

/** 读出保存的设备（打开控制台时） */
export async function loadDevices() {
  const list = await api.loadDevices().catch((e) => {
    console.warn("can't load the saved devices", e);
    return null;
  });
  // 读的时候控制台里可能已经记下了新连上的（很少见）：合在一起
  const now = store.get().devices;
  const merged = list
    ? devices.sortDevices([
        ...now,
        ...list.filter((d) => !now.some((x) => x.code === d.code && (x.server ?? null) === (d.server ?? null))),
      ])
    : now;
  store.setDevices(merged.slice(0, devices.MAX_DEVICES), list !== null);
  if (list && now.length > 0) saveDevices();
}

/** 保存：一次只存一份，存的时候取最新的列表（连续几次变化只存最后一次，也不会旧的盖掉新的） */
let saving: Promise<void> = Promise.resolve();
let dirty = false;
/** 还没存完的次数 */
let unsaved = 0;

function saveDevices() {
  if (!store.get().devicesSaved) return;
  dirty = true;
  unsaved++;
  saving = saving.then(async () => {
    try {
      if (!dirty) return;
      dirty = false;
      await api.saveDevices(store.get().devices).catch((e) => console.warn("can't save the devices", e));
    } finally {
      unsaved--;
    }
  });
}

function setDevices(list: SavedDevice[]) {
  if (list === store.get().devices) return;
  store.setDevices(list);
  saveDevices();
}

/** 连上了：记下这台电脑（名字、系统、重连凭证、画质、鼠标模式、所属服务端、时间） */
export function rememberSession(s: RemoteSession) {
  const seen = {
    code: s.code,
    name: s.hostName,
    os: s.hostOs,
    resume: s.resumeToken,
    quality: s.settings,
    hostKey: s.hostKey,
    mouse: s.mouseMode,
    server: s.server,
    swapCtrlCommand: s.swapCtrlCommandPref,
    systemKeys: s.systemKeysMode === "auto" ? null : s.systemKeysMode,
    privacy: s.privacyWanted,
  };
  setDevices(devices.remember(store.get().devices, seen, Date.now()));
}

/** 终端 / 端口映射连上了：同样记下这台电脑（画质、鼠标模式这些桌面的偏好不动） */
function rememberLightSession(s: TerminalSession | TunnelSession) {
  const seen = {
    code: s.code,
    name: s.hostName,
    os: s.hostOs,
    resume: s.resumeToken,
    quality: null,
    hostKey: s.hostKey,
    server: s.server,
  };
  setDevices(devices.remember(store.get().devices, seen, Date.now()));
}

/** 画质改了：下次用同样的画质连（只更新已经记下的） */
function rememberQuality(s: RemoteSession) {
  setDevices(devices.patchDevice(store.get().devices, s.code, { quality: s.settings }, s.server));
}

/** 输入偏好按设备记住（只更新已经记下的） */
function rememberInputSettings(s: RemoteSession) {
  setDevices(
    devices.patchDevice(
      store.get().devices,
      s.code,
      {
        mouse: s.mouseMode,
        swapCtrlCommand: s.swapCtrlCommandPref,
        systemKeys: s.systemKeysMode === "auto" ? null : s.systemKeysMode,
      },
      s.server,
    ),
  );
}

/** 隐私屏默认开关按设备记住（仅更新用户主动切换且已记住的设备） */
function rememberPrivacy(s: RemoteSession) {
  setDevices(
    devices.patchDevice(store.get().devices, s.code, { privacy: s.privacyWanted }, s.server),
  );
}

export const renameDevice = (code: string, name: string, server?: string | null) =>
  setDevices(devices.renameDevice(store.get().devices, code, name, server));
export const forgetDevice = (code: string, server?: string | null) =>
  setDevices(devices.forgetDevice(store.get().devices, code, server));
export const restoreDevice = (d: SavedDevice) => setDevices(devices.restoreDevice(store.get().devices, d));

/** 等正在保存的存完（关闭窗口之前） */
const devicesSaved = () => Promise.race([saving, new Promise((r) => setTimeout(r, 1500))]);

/** 键盘回到当前会话的远程画面（关掉主菜单之后等） */
export function focusActive() {
  const st = store.get();
  st.sessions.find((s) => s.id === st.view)?.focus();
}

/** 主页上的连接：清空输入（画质、服务器的选择留着） */
export function resetDraft() {
  const { preset, server } = store.get().draft;
  store.patchDraft({ ...emptyDraft(), preset, server });
}

// ── 关闭窗口 ──

/** 还连着（或者在等、在重连）的会话数：为 0 时关闭窗口不会丢掉什么，不用问 */
const activeSessions = () => store.get().sessions.filter((s) => s.state !== "closed").length;

/**
 * 窗口要关闭了（标题栏的关闭按钮、任务栏、Alt+F4、macOS 的红灯，见 App 里的 onCloseRequested）：
 * 关闭窗口 = 断开所有会话（本机的被控端不受影响，一直在托盘里运行），有会话时先问一下。返回 true 表示直接关
 */
export function allowClose(): boolean {
  const n = activeSessions();
  if (n > 0) {
    store.setConfirm({ kind: "close", sessions: n });
    return false;
  }
  // 我的设备还没存完：存完再关
  if (unsaved > 0) {
    void devicesSaved().then(() => api.frame?.destroy());
    return false;
  }
  return true;
}

/** 用户确认之后关闭窗口 */
export async function closeWindow() {
  store.setConfirm(null);
  await devicesSaved();
  await api.frame?.destroy();
}

/** 用户确认之后退出 Airhand（被控端也停下） */
export async function quitApp() {
  store.setConfirm(null);
  await devicesSaved();
  hostAction({ cmd: "quit" });
}

// ── 全屏 ──

// Keyboard Lock API：全屏时捕获 Win、Alt+Tab 等系统快捷键并发送给远端
type KeyboardLock = { lock?: (codes?: string[]) => Promise<void>; unlock?: () => void };
const keyboardApi = () => (navigator as Navigator & { keyboard?: KeyboardLock }).keyboard;

// macOS 桌面版只用窗口全屏：WKWebView 不支持键盘锁定，网页全屏没有用处，
// 而且 WebKit 会把网页挪进它自己的全屏窗口，再加上窗口全屏就成了两个全屏空间
const WEB_FULLSCREEN = !(api.frame && OS === "mac");

function allowWebKeyboardLock(): boolean {
  const st = store.get();
  const active = st.sessions.find((s) => s.id === st.view);
  return !active || !isDesktop(active) || active.systemKeysMode !== "off";
}

/** 网页版 / WebView2 在全屏期间动态开启或释放 Keyboard Lock */
export async function syncWebKeyboardLock(enabled: boolean) {
  if (!WEB_FULLSCREEN || !document.fullscreenElement) return;
  if (enabled) await keyboardApi()?.lock?.().catch(() => {});
  else keyboardApi()?.unlock?.();
}

/** 进入 / 退出全屏（网页全屏 + 键盘锁定 + 窗口全屏）。可以重复调用 */
export async function applyFullscreen(on: boolean) {
  if (WEB_FULLSCREEN && on) {
    // 先进入网页全屏（Keyboard Lock 的前提），再让窗口全屏
    if (!document.fullscreenElement) await document.documentElement.requestFullscreen?.().catch(() => {});
    if (allowWebKeyboardLock()) await keyboardApi()?.lock?.().catch(() => {});
  } else if (WEB_FULLSCREEN) {
    keyboardApi()?.unlock?.();
    if (document.fullscreenElement) await document.exitFullscreen().catch(() => {});
  }
  await api.setWindowFullscreen(on).catch(() => {});
}

export async function toggleFullscreen() {
  const next = !store.get().immersive;
  store.setImmersive(next);
  await applyFullscreen(next);
}

