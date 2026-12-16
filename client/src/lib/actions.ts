// 跨组件的操作：连接、我的设备、重新打开关闭的会话、关闭窗口（先确认）、对本机的操作、全屏。
import { api, toProblem, type ExtensionResolution, type HostAction, type QualitySettings, type SavedDevice } from "./api";
import { extensionResolution, followsScreen, screenResolution, type ExtensionChoice } from "./connection-form";
import * as devices from "./devices";
import { pageFullscreen } from "./keyboard-lock";
import { OS } from "./platform";
import { RemoteSession, type DesktopMode } from "./session";
import { emptyDraft, isDesktop, selectedRelay, store, type Session } from "./store";
import type { TerminalSession } from "./terminal";
import type { TunnelSession } from "./tunnel";

export { fmtCode } from "./devices";

/** 终端模块还在加载时也允许取消。每次尝试有独立标识，旧结果不能覆盖新草稿。 */
type Pending = { session?: Session };
let pending: Pending | null = null;

/**
 * 怎么连：配对码（对方要求配对时；对方的身份变了、用户确认是重装之后也是重新配对，
 * 配对码认的就是对方，记着的旧公钥不作数，见 airhand_proto::handshake 的"身份"）
 */
export interface OpenOptions {
  pairing?: string | null;
  /** 从已有会话开应用或重新打开标签时，沿用原服务器。 */
  server?: string;
  privacy?: boolean;
  rememberPairing?: boolean;
}

function targetFor(opts: OpenOptions) {
  if (store.get().savingServers) return null;
  if (opts.server !== undefined) store.selectServer(opts.server);
  const { server, link } = selectedRelay(store.get());
  if (!server || !link || (opts.server !== undefined && opts.server !== server)) return null;
  return { server, link };
}

export async function localScreen() {
  return (await api.frame?.monitorSize().catch(() => null)) ?? screenResolution();
}

/** 拖到另一块显示器、系统旋转时重新读屏幕像素，不根据窗口宽高判方向。 */
export function watchLocalScreen(update: (size: ExtensionResolution) => void) {
  let timer: number;
  let revision = 0;
  const refresh = () => {
    const current = ++revision;
    clearTimeout(timer);
    timer = window.setTimeout(async () => {
      const size = await localScreen();
      if (current === revision && size.width > 0 && size.height > 0) update(size);
    }, 150);
  };
  refresh();
  const unlisten = api.frame?.onMoved(refresh);
  window.addEventListener("resize", refresh);
  window.addEventListener("focus", refresh);
  window.screen.orientation?.addEventListener("change", refresh);
  return () => {
    revision++;
    clearTimeout(timer);
    unlisten?.();
    window.removeEventListener("resize", refresh);
    window.removeEventListener("focus", refresh);
    window.screen.orientation?.removeEventListener("change", refresh);
  };
}

/**
 * 连接控制码为 `code` 的电脑，在主页上显示进度和错误，连上后打开一个会话标签。
 * 已经有这台电脑的标签：切过去（断开了就重新连接）。
 */
export async function openSession(code: string, settings: QualitySettings, opts: OpenOptions & { mode?: DesktopMode; extension?: ExtensionChoice } = {}): Promise<void> {
  const target = targetFor(opts);
  if (!target) return;
  const st = store.get();
  const mode = opts.mode ?? "desktop";
  let extension = mode === "extension" ? opts.extension : undefined;
  if (mode === "extension" && !extension) {
    const draft = st.draft.resolution;
    const follow = followsScreen(draft);
    const screen = draft.local || follow ? await localScreen() : undefined;
    // 读系统显示器期间可能换了目标，或者已经从另一个入口发起连接。
    if (store.get().draft !== st.draft || store.get().view !== st.view) return;
    const size = extensionResolution(draft, screen);
    if (!size) {
      store.patchDraft({ mode, resolutionError: true });
      return;
    }
    extension = { ...size, follow };
  }
  // 仅观看绝不能复用能操作的标签。同一台电脑的不同应用仍可同时打开。
  const id = { server: target.server, code };
  const dup = mode !== "application" && st.sessions.filter(isDesktop).find((s) => s.mode === mode && devices.sameDevice(s, id));
  if (dup && dup.state === "closed" && extension &&
      (dup.extension?.width !== extension.width || dup.extension.height !== extension.height || dup.extension.follow !== extension.follow)) {
    store.remove(dup.id);
  } else if (dup) {
    store.setView(dup.id);
    if (dup.state === "closed") {
      if (opts.pairing) dup.pairWith(opts.pairing, opts.rememberPairing);
      else dup.reconnect();
    }
    return;
  }
  if (st.draft.busy) return;
  if (st.view !== "home") store.setView("home");
  const saved = st.devices.find((d) => devices.sameDevice(d, id));
  const privacy = opts.privacy ?? saved?.privacy ?? false;
  const rememberPairing = opts.rememberPairing ?? !!saved;
  store.patchDraft({ code, pairing: opts.pairing ?? "", busy: true, error: null, mode, privacy, rememberPairing });
  // 我的设备里有：带着上次的重连凭证连（对方不在线时等它上线，而不是报错），连上之前就显示它的名字；
  // 只认记着的对方公钥（带着配对码时认配对码，连上之后记下对方现在的公钥）
  const attempt: Pending = {};
  pending = attempt;
  let s: RemoteSession;
  try {
    s = new RemoteSession(target, code, settings, saved, opts.pairing, mode, extension, privacy, rememberPairing);
    attempt.session = s;
    await s.open();
  } catch (e) {
    if (pending === attempt) failConnect(e);
    return;
  }
  if (pending !== attempt) return;
  pending = null;
  store.add(s);
  const shouldRemember = (session: RemoteSession) => session.rememberPairing ||
    store.get().devices.some((d) => devices.sameDevice(d, session));
  if (s.sid !== null && shouldRemember(s)) rememberSession(s);
  s.onConnected = (session) => { if (shouldRemember(session)) rememberSession(session); };
  s.onSettingsChange = rememberQuality;
  s.onInputSettingsChange = rememberInputSettings;
  s.onPrivacyChange = rememberPrivacy;
}

/**
 * 在控制码为 `code` 的电脑上开一个远程终端（不传画面，见 terminal.ts），在主页上显示进度和错误，连上后打开一个终端标签。
 * 同一台电脑可以开好几个终端（每个标签一个）
 */
export async function openTerminal(code: string, opts: OpenOptions = {}): Promise<void> {
  return openLightSession("terminal", code, opts);
}

/** 打开到控制码为 `code` 的电脑的端口映射标签。 */
export async function openTunnel(code: string, opts: OpenOptions = {}): Promise<void> {
  return openLightSession("tunnel", code, opts);
}

async function openLightSession(kind: "terminal" | "tunnel", code: string, opts: OpenOptions): Promise<void> {
  const target = targetFor(opts);
  if (!target) return;
  if (kind === "tunnel" && !target.link.tunnelAdd) return;
  const st = store.get();
  if (st.draft.busy) return;
  if (st.view !== "home") store.setView("home");
  const mode = kind === "terminal" ? "terminal" : "tunnel";
  store.patchDraft({ code, pairing: opts.pairing ?? "", busy: true, error: null, mode,
    rememberPairing: opts.rememberPairing ?? false });
  const saved = st.devices.find((d) => devices.sameDevice(d, { server: target.server, code }));
  const rememberPairing = opts.rememberPairing ?? !!saved;
  const attempt: Pending = {};
  pending = attempt;
  let s: TerminalSession | TunnelSession;
  try {
    if (kind === "terminal") {
      const { TerminalSession } = await import("./terminal");
      s = new TerminalSession(target, code, saved, opts.pairing, rememberPairing);
    } else {
      const { TunnelSession } = await import("./tunnel");
      s = new TunnelSession(target, code, saved, opts.pairing, rememberPairing);
    }
    if (pending !== attempt) return;
    attempt.session = s;
    await s.open();
  } catch (e) {
    if (pending === attempt) failConnect(e);
    return;
  }
  if (pending !== attempt) return;
  pending = null;
  store.add(s);
  const shouldRemember = () => s.rememberPairing || store.get().devices.some((d) => devices.sameDevice(d, s));
  if (s.sid !== null && shouldRemember()) rememberLightSession(s);
  s.onConnected = () => { if (shouldRemember()) rememberLightSession(s); };
}

function failConnect(e: unknown) {
  const error = toProblem(e);
  pending?.session?.dispose();
  pending = null;
  store.patchDraft({ busy: false, error, pairing: "" });
}

/** 放弃主页上正在进行的连接 */
export function cancelConnect() {
  if (!pending) return;
  const { session } = pending;
  pending = null;
  session?.dispose();
  store.patchDraft({ busy: false, error: null, pairing: "" });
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
  if (r.settings && r.mode !== "terminal" && r.mode !== "tunnel")
    void openSession(r.code, r.settings, { server: r.server, mode: r.mode, extension: r.extension });
  else if (r.mode === "tunnel") void openTunnel(r.code, { server: r.server });
  else void openTerminal(r.code, { server: r.server });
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
  const merged = list ? devices.sortDevices([...now, ...list.filter((d) => !now.some((x) => devices.sameDevice(x, d)))]) : now;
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
    server: s.server,
    code: s.code,
    name: s.hostName,
    os: s.hostOs,
    resume: s.resumeToken,
    quality: s.settings,
    hostKey: s.hostKey,
    mouse: s.mode === "desktop" ? s.mouseMode : undefined,
    swapCtrlCommand: s.swapCtrlCommandPref,
    systemKeys: s.systemKeysMode === "auto" ? null : s.systemKeysMode,
    privacy: s.privacyWanted,
  };
  setDevices(devices.remember(store.get().devices, seen, Date.now()));
}

/** 终端 / 端口映射连上了：同样记下这台电脑（画质、鼠标模式这些桌面的偏好不动） */
function rememberLightSession(s: TerminalSession | TunnelSession) {
  const seen = {
    server: s.server,
    code: s.code,
    name: s.hostName,
    os: s.hostOs,
    resume: s.resumeToken,
    quality: null,
    hostKey: s.hostKey,
  };
  setDevices(devices.remember(store.get().devices, seen, Date.now()));
}

/** 画质改了：下次用同样的画质连（只更新已经记下的） */
function rememberQuality(s: RemoteSession) {
  setDevices(devices.patchDevice(store.get().devices, s, { quality: s.settings }));
}

/** 输入偏好按设备记住（只更新已经记下的） */
function rememberInputSettings(s: RemoteSession) {
  setDevices(
    devices.patchDevice(
      store.get().devices,
      s,
      {
        mouse: s.mouseMode,
        swapCtrlCommand: s.swapCtrlCommandPref,
        systemKeys: s.systemKeysMode === "auto" ? null : s.systemKeysMode,
      },
    ),
  );
}

/** 隐私屏默认开关按设备记住（仅更新用户主动切换且已记住的设备） */
function rememberPrivacy(s: RemoteSession) {
  setDevices(devices.patchDevice(store.get().devices, s, { privacy: s.privacyWanted }));
}

export const renameDevice = (id: devices.DeviceId, name: string) =>
  setDevices(devices.renameDevice(store.get().devices, id, name));
export const forgetDevice = (id: devices.DeviceId) => setDevices(devices.forgetDevice(store.get().devices, id));
export const restoreDevice = (d: SavedDevice) => setDevices(devices.restoreDevice(store.get().devices, d));

/** 等正在保存的存完（关闭窗口之前） */
const devicesSaved = () => Promise.race([saving, new Promise((r) => setTimeout(r, 1500))]);

/** 键盘回到当前会话的远程画面（关掉主菜单之后等） */
export function focusActive() {
  const st = store.get();
  st.sessions.find((s) => s.id === st.view)?.focus();
}

/** 清空输入，保留服务器、连接方式和画质。 */
export function resetDraft() {
  const { preset, server, mode, resolution } = store.get().draft;
  store.patchDraft({ ...emptyDraft(), preset, server, mode, resolution });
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

// macOS 桌面版只用窗口全屏：WKWebView 不支持键盘锁定，网页全屏没有用处，
// 而且 WebKit 会把网页挪进它自己的全屏窗口，再加上窗口全屏就成了两个全屏空间
const WEB_FULLSCREEN = !(api.frame && OS === "mac");

/** 进入 / 退出全屏（网页全屏 + 键盘锁定 + 窗口全屏）。可以重复调用 */
export async function applyFullscreen(on: boolean) {
  if (WEB_FULLSCREEN) await pageFullscreen(document).setImmersive(on);
  await api.setWindowFullscreen(on).catch(() => {});
}

export async function toggleFullscreen() {
  const next = !store.get().immersive;
  store.setImmersive(next);
  await applyFullscreen(next);
}

