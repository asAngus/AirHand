// 网页版：浏览器打开 airhand-web 的端口，控制端服务跑在那台机器上（web/src/console.rs）。
//
// 会话和桌面版一样走 WebSocket（console.ts），连的是同一个端口的 `/ws`。网页版自己的：
// * 剪贴板在浏览器里同步（navigator.clipboard），规则与桌面版相同：只同步连接之后的变化，并抑制回声；
// * 没有被控端、托盘和窗口；"我的设备"不保存。
import type { AppInfo, Backend, Command, ConnectOptions, Problem, SessionEvent, SessionInfo } from "../api";
import { ConsoleLink, type MediaView } from "../console";
import { blobToPngBytes, readAllBytes } from "../files";
import { getLang } from "../i18n";
import { THEME_KEY, type ThemePref } from "../theme";
import { browserWallpaper, type Wallpaper } from "../wallpaper";

/** 一个会话的剪贴板同步 */
interface Clip {
  /** connect 返回之后才知道 */
  sid: number | null;
  /** 是否同步 */
  enabled: boolean;
  /** 双方已经一致的剪贴板文本；null 表示还没读到过本机剪贴板（第一次读到的内容不发送） */
  synced: string | null;
  /** 双方已经一致的剪贴板图片指纹 */
  syncedImage?: string | null;
}

/** 与 airhand_proto::session::MAX_CLIPBOARD_TEXT 相同（按字符数粗略限制，服务端还会按字节检查） */
const MAX_CLIPBOARD = 1 << 20;
const MAX_CLIPBOARD_IMAGE = 16 << 20;
const CLIPBOARD_POLL_MS = 1000;

type ClipPending =
  | { text: string; revision: number; source: Clip }
  | { image: Uint8Array; hash: string; revision: number };

function imageHash(bytes: Uint8Array): string {
  let h1 = 0x811c9dc5;
  let h2 = 0x9e3779b9;
  for (let i = 0; i < bytes.length; i++) {
    h1 = Math.imul(h1 ^ bytes[i], 0x01000193) >>> 0;
    h2 = Math.imul(h2 ^ bytes[i], 0x85ebca6b) >>> 0;
  }
  return `${bytes.length}:${h1.toString(16)}:${h2.toString(16)}`;
}

/** 同一个地址（也可能在反向代理的子路径下）的 `ws` */
function consoleUrl(): string {
  const url = new URL("ws", location.href);
  url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
  url.search = "";
  url.hash = "";
  return url.href;
}

class WebConsole extends ConsoleLink implements Backend {
  readonly kind = "web" as const;
  /** 在浏览器的标签页里，没有自己的窗口 */
  readonly frame = null;

  private clips = new Set<Clip>();
  /** 最近一次读到 / 写入的本机剪贴板文本 */
  private clipSeen: string | null = null;
  /** 最近一次读到 / 写入的本机剪贴板图片指纹 */
  private clipImageSeen: string | null = null;
  /** 页面没有焦点时浏览器不让写剪贴板：先记下，回到页面时再写 */
  private clipToWrite: ClipPending | null = null;
  private clipRevision = 0;
  private clipWriteTask: Promise<void> | null = null;
  private clipBusy = false;

  constructor() {
    super(async () => consoleUrl());
    setInterval(() => {
      if (document.hasFocus()) void this.syncClipboard(false);
    }, CLIPBOARD_POLL_MS);
    // 在别的程序里复制完切回来：马上同步
    window.addEventListener("focus", () => void this.syncClipboard(false));
  }

  override async appInfo(): Promise<AppInfo> {
    // 界面语言由浏览器决定
    return { ...(await super.appInfo()), lang: getLang() };
  }

  override async connect(
    code: string,
    opts: ConnectOptions,
    view: MediaView | null,
    onEvent: (ev: SessionEvent) => void,
    clipboard: boolean,
  ): Promise<SessionInfo> {
    const clip: Clip = { sid: null, enabled: clipboard, synced: this.clipSeen, syncedImage: this.clipImageSeen ?? null };
    this.clips.add(clip);
    const events = (ev: SessionEvent) => {
      if (ev.type === "viewOnly" && (ev.on || ev.locked)) this.pauseClipboard(clip);
      if (ev.type === "clipboard") return this.remoteClipboard(clip, ev.text);
      if (ev.type === "clipboardImage") {
        void this.remoteClipboardImage(clip, ev, onEvent);
        return;
      }
      if (ev.type === "closed") this.clips.delete(clip);
      onEvent(ev);
    };
    try {
      const info = await super.connect(code, opts, view, events, clipboard);
      clip.sid = info.sid;
      return info;
    } catch (e) {
      this.clips.delete(clip);
      throw e;
    }
  }

  /** 剪贴板同步的开关在浏览器里 */
  override command(c: Command): Promise<void> {
    if (c.cmd === "clipboardSync") return this.clipboardSync(c.sid, c.enabled);
    if (c.cmd === "disconnect") for (const clip of this.clips) if (clip.sid === c.sid) this.clips.delete(clip);
    return super.command(c);
  }

  // ───────────────────────── 剪贴板 ─────────────────────────

  /** `ask`：没有权限时请求权限（只在用户操作时这样做，浏览器会弹出询问） */
  private async hasReadPermission(ask: boolean): Promise<boolean> {
    if (ask) return true;
    try {
      const p = await navigator.permissions.query({ name: "clipboard-read" as PermissionName });
      return p.state === "granted";
    } catch {
      // 不支持查询这个权限（例如 Firefox）：只在用户操作时读
      return false;
    }
  }

  private async readClipboard(ask: boolean): Promise<string | null> {
    if (!navigator.clipboard?.readText || !(await this.hasReadPermission(ask))) return null;
    try {
      return await navigator.clipboard.readText();
    } catch {
      return null;
    }
  }

  private async readFirstClipboardImage(): Promise<Uint8Array | null> {
    if (!navigator.clipboard?.read) return null;
    const items = await navigator.clipboard.read();
    for (const item of items) {
      const mime = item.types.find((t) => t.startsWith("image/"));
      if (!mime) continue;
      const blob = await item.getType(mime);
      const png = await blobToPngBytes(blob);
      if (png && png.length > 0 && png.length <= MAX_CLIPBOARD_IMAGE) return png;
    }
    return null;
  }

  private async readClipboardImage(ask: boolean): Promise<Uint8Array | null> {
    if (!navigator.clipboard?.read || !(await this.hasReadPermission(ask))) return null;
    try {
      return await this.readFirstClipboardImage();
    } catch {
      return null;
    }
  }

  private writeClipboard(text: string, source: Clip): Promise<void> {
    this.clipToWrite = { text, revision: ++this.clipRevision, source };
    return this.flushClipboard().then(() => {});
  }

  async writeClipboardImage(png: Uint8Array): Promise<boolean> {
    if (typeof ClipboardItem === "undefined" || !navigator.clipboard?.write) return false;
    const hash = imageHash(png);
    const copy = new Uint8Array(png.length);
    copy.set(png);
    this.clipImageSeen = hash;
    for (const c of this.clips) c.syncedImage = hash;
    this.clipToWrite = { image: copy, hash, revision: ++this.clipRevision };
    return await this.flushClipboard();
  }

  /** 串行写入，只保留最新待执行值；旧调用的失败不能恢复已经被替换的重试。 */
  private flushClipboard(): Promise<boolean> {
    if (this.clipWriteTask) return this.clipWriteTask.then(() => this.clipToWrite === null);
    let ok = true;
    const drain = async () => {
      while (this.clipToWrite !== null) {
        const update = this.clipToWrite;
        try {
          if ("text" in update) {
            await navigator.clipboard.writeText(update.text);
          } else {
            const copy = new Uint8Array(update.image.length);
            copy.set(update.image);
            await navigator.clipboard.write([new ClipboardItem({ "image/png": new Blob([copy], { type: "image/png" }) })]);
          }
        } catch {
          ok = false;
          if (this.clipToWrite === update) break; // 等下次获得焦点再试
          continue; // 已有更新的值，继续写最新的
        }
        if (this.clipToWrite === update) {
          if ("text" in update) this.clipSeen = update.text;
          else this.clipImageSeen = update.hash;
          this.clipToWrite = null;
          ok = true;
        }
      }
    };
    this.clipWriteTask = drain().finally(() => {
      this.clipWriteTask = null;
    });
    return this.clipWriteTask.then(() => ok);
  }

  /** 被控端复制了文本 */
  private remoteClipboard(clip: Clip, text: string) {
    if (!clip.enabled) return;
    clip.synced = text;
    void this.writeClipboard(text, clip);
  }

  /** 被控端复制了图片：先拉取 PNG 并尝试写入浏览器剪贴板；受限浏览器无法静默写入时交给界面提示复制/下载 */
  private async remoteClipboardImage(
    clip: Clip,
    ev: Extract<SessionEvent, { type: "clipboardImage" }>,
    onEvent: (ev: SessionEvent) => void,
  ) {
    if (!clip.enabled || clip.sid === null) return;
    try {
      const png = await readAllBytes(this, clip.sid, ev.clip, "clipboard.png", ev.size);
      if (png.length === 0) return;
      const hash = imageHash(png);
      clip.syncedImage = hash;
      const wrote = await this.writeClipboardImage(png);
      if (!wrote) {
        if (this.clipToWrite && "image" in this.clipToWrite && this.clipToWrite.hash === hash) {
          this.clipToWrite = null;
        }
        onEvent(ev);
      }
    } catch {
      // 对端已切换剪贴板内容或连接断开
    }
  }

  /**
   * 本机剪贴板有变化就发给打开了同步的会话。
   *
   * 读到空的时候不发 clipboardCleared：网页版的文件是粘贴时才公告的（见 Session.offerFiles），
   * 浏览器剪贴板里是文件时 readText 也是空的，发了会把刚粘贴的文件撤回。换成文字时 Rust 那边会撤回
   */
  private async syncClipboard(ask: boolean) {
    if (this.clipBusy) return;
    this.clipBusy = true;
    try {
      if (document.hasFocus()) await this.flushClipboard();
      if (this.clipToWrite !== null || this.clipWriteTask !== null) return;
      if (![...this.clips].some((c) => c.enabled && c.sid !== null)) return;
      const revision = this.clipRevision;
      const text = await this.readClipboard(ask);
      // 读取期间收到远端更新：这个读结果属于更早的状态，不能回传。
      if (revision !== this.clipRevision) return;
      if (text !== null && text !== "" && text.length <= MAX_CLIPBOARD) {
        this.clipSeen = text;
        for (const c of this.clips) {
          if (c.synced === null) {
            c.synced = text;
          } else if (c.sid !== null && c.synced !== text) {
            // 关闭同步的会话也要记下，否则重新打开时会把旧内容发过去
            c.synced = text;
            if (c.enabled) void super.command({ cmd: "clipboard", sid: c.sid, text }).catch(() => {});
          }
        }
        return;
      }
      const png = await this.readClipboardImage(ask);
      if (revision !== this.clipRevision || !png) return;
      const hash = imageHash(png);
      this.clipImageSeen = hash;
      for (const c of this.clips) {
        if (c.syncedImage == null) {
          c.syncedImage = hash;
        } else if (c.sid !== null && c.syncedImage !== hash) {
          c.syncedImage = hash;
          if (c.enabled) void super.offerImage(c.sid, png).catch(() => {});
        }
      }
    } finally {
      this.clipBusy = false;
    }
  }

  private pauseClipboard(clip: Clip) {
    clip.enabled = false;
    clip.synced = null;
    if (this.clipToWrite && "source" in this.clipToWrite && this.clipToWrite.source === clip) this.clipToWrite = null;
  }

  private async clipboardSync(sid: number, enabled: boolean) {
    const clip = [...this.clips].find((c) => c.sid === sid);
    if (!clip) return;
    if (!enabled) return this.pauseClipboard(clip);
    clip.enabled = true;
    clip.synced = null;
    // 不补发关闭期间复制的内容，包括恢复控制时暂时没有读取权限的情况。
    const revision = this.clipRevision;
    const text = await this.readClipboard(true);
    if (clip.enabled && revision === this.clipRevision && this.clipToWrite === null && text !== null) {
      clip.synced = text;
      this.clipSeen = text;
    }
  }

  async localClipboardText() {
    const text = await this.readClipboard(true);
    if (text === null) throw { kind: "clipboardBlocked" } satisfies Problem;
    return text;
  }

  async localClipboardImage() {
    if (!navigator.clipboard?.read) throw { kind: "clipboardBlocked" } satisfies Problem;
    try {
      return await this.readFirstClipboardImage();
    } catch {
      throw { kind: "clipboardBlocked" } satisfies Problem;
    }
  }

  // 网页版没有托盘和窗口
  async setLanguage() {}
  /** 未设置时默认深色，用户明确选择的“跟随系统”也必须保存。 */
  async setTheme(theme: ThemePref) {
    localStorage.setItem(THEME_KEY, theme);
  }
  loadWallpaper() {
    return browserWallpaper();
  }
  async saveWallpaper(value: Wallpaper) {
    await browserWallpaper(value);
  }
  onLangChanged() {
    return () => {};
  }
  async setWindowFullscreen() {}
  onWindowFullscreenExit() {
    return () => {};
  }
  // 网页版不保存"我的设备"（不写浏览器的存储）：只在本页面的内存里，刷新后清空
  async loadDevices() {
    return null;
  }
  async saveDevices() {}
}

export function webBackend(): Backend {
  return new WebConsole();
}
