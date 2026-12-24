// "我的设备"的列表操作（纯函数）。保存在 config.toml 的 [[device]] 里（见 Rust 端 devices.rs），
// 每次变化都把整个列表交给 api.saveDevices（见 actions.ts）。
import type { MouseMode, Platform, QualitySettings, ResumeToken, SavedDevice, SystemKeysMode } from "./api";

/** 最多保存多少台（与 Rust 端 devices::MAX 相同） */
export const MAX_DEVICES = 50;

export type DeviceId = Pick<SavedDevice, "server" | "code">;
export const sameDevice = (a: DeviceId, b: DeviceId) => a.server === b.server && a.code === b.code;

/** 按最近使用顺序保留每条记录的原服务器。移除服务器只隐藏卡片，不删除配对。 */
export function devicesOnRelays<R extends { server: string }>(
  devices: SavedDevice[], relays: R[], onlyServer?: string,
) {
  const byServer = new Map(relays.map((r) => [r.server, r]));
  return devices.flatMap((device) => {
    const relay = byServer.get(device.server);
    return relay && (onlyServer === undefined || device.server === onlyServer) ? [{ device, relay }] : [];
  });
}

/** 控制码显示成 "123 456" */
export const fmtCode = (code: string) => (code.length === 6 ? `${code.slice(0, 3)} ${code.slice(3)}` : code);

/** 显示的名字：自己起的名字 > 对方的设备名 > 控制码 */
export const deviceTitle = (d: SavedDevice) => d.alias?.trim() || d.name.trim() || fmtCode(d.code);

/** 历史记录只有系统名称，Linux 上可能是发行版的 PRETTY_NAME（例如 Ubuntu 24.04 LTS）。 */
export function devicePlatform(os: string): Platform | "unknown" {
  if (/android/i.test(os)) return "android";
  if (/\b(ios|ipados|iphone|ipad)\b/i.test(os)) return "ios";
  if (/\b(mac|macos|macintosh|os x|darwin|apple)\b/i.test(os)) return "mac";
  if (/\bwin(dows|32|64|\d+|\b)/i.test(os)) return "windows";
  if (/linux|ubuntu|debian|fedora|centos|red hat|suse|manjaro|nixos|pop!_os|deepin|kylin|统信|麒麟|\b(arch|mint|uos|rhel)\b/i.test(os)) return "linux";
  return "unknown";
}

/** 最近连过的在前面 */
export const sortDevices = (list: SavedDevice[]) => [...list].sort((a, b) => b.lastUsed - a.lastUsed);

/** 连上了：记下（或更新）这台电脑。自己起的名字保留，对方的名字、系统、凭证、画质、鼠标模式用这次的 */
export function remember(
  list: SavedDevice[],
  seen: DeviceId & {
    name: string;
    os: string;
    resume: ResumeToken | null;
    quality: QualitySettings | null;
    hostKey?: string | null;
    mouse?: MouseMode | null;
    swapCtrlCommand?: boolean | null;
    systemKeys?: SystemKeysMode | null;
    privacy?: boolean;
  },
  now: number,
): SavedDevice[] {
  const old = list.find((d) => sameDevice(d, seen));
  const d: SavedDevice = {
    server: seen.server,
    code: seen.code,
    alias: old?.alias ?? null,
    name: seen.name.trim() || old?.name || "",
    os: seen.os.trim() || old?.os || "",
    resume: seen.resume ?? old?.resume ?? null,
    lastUsed: now,
    quality: seen.quality ?? old?.quality ?? null,
    mouse: seen.mouse ?? old?.mouse ?? null,
    swapCtrlCommand: seen.swapCtrlCommand !== undefined ? seen.swapCtrlCommand : (old?.swapCtrlCommand ?? null),
    systemKeys: seen.systemKeys !== undefined ? seen.systemKeys : (old?.systemKeys ?? null),
    privacy: seen.privacy ?? old?.privacy ?? false,
    // 只在用户更改时更新，连接和重连（包括终端、扩展屏）不覆盖。
    autoPrivacy: old?.autoPrivacy ?? old?.privacy ?? false,
    autoHostMute: old?.autoHostMute ?? false,
    viewStyle: old?.viewStyle ?? null,
    virtualDisplay: old?.virtualDisplay ?? null,
    virtualLayout: old?.virtualLayout,
    // 对方的公钥：连上时确认过的（第一次连上、或者用户信任了新的身份）代替旧的
    hostKey: seen.hostKey ?? old?.hostKey ?? null,
  };
  return restoreDevice(list, d);
}

/** 更新设备名或会话偏好（列表里没有就什么也不变） */
type DevicePatch = Partial<Pick<SavedDevice,
  "alias" | "quality" | "mouse" | "swapCtrlCommand" | "systemKeys" | "privacy" |
  "autoPrivacy" | "autoHostMute" | "viewStyle" | "virtualDisplay" | "virtualLayout"
>>;
const exactId = (id: DeviceId | string, server?: string | null): DeviceId | null =>
  typeof id !== "string" ? id : server == null ? null : { code: id, server };

export function patchDevice(list: SavedDevice[], id: DeviceId, patch: DevicePatch): SavedDevice[];
export function patchDevice(list: SavedDevice[], code: string, patch: DevicePatch, server?: string | null): SavedDevice[];
export function patchDevice(list: SavedDevice[], id: DeviceId | string, patch: DevicePatch, server?: string | null) {
  const exact = exactId(id, server);
  const matches = (d: SavedDevice) => exact ? sameDevice(d, exact) : d.code === id;
  if (!list.some(matches)) return list;
  return list.map((d) => matches(d) ? { ...d, ...patch } : d);
}

/** 重命名：和对方的设备名一样、或者清空，就是不另起名字 */
export function renameDevice(list: SavedDevice[], id: DeviceId, name: string): SavedDevice[];
export function renameDevice(list: SavedDevice[], code: string, name: string, server?: string | null): SavedDevice[];
export function renameDevice(list: SavedDevice[], id: DeviceId | string, name: string, server?: string | null) {
  const exact = exactId(id, server);
  const d = list.find((x) => exact ? sameDevice(x, exact) : x.code === id);
  if (!d) return list;
  const n = name.trim();
  const patch = { alias: n && n !== d.name ? n : null };
  return exact ? patchDevice(list, exact, patch) : patchDevice(list, id as string, patch);
}

export function forgetDevice(list: SavedDevice[], id: DeviceId): SavedDevice[];
export function forgetDevice(list: SavedDevice[], code: string, server?: string | null): SavedDevice[];
export function forgetDevice(list: SavedDevice[], id: DeviceId | string, server?: string | null) {
  const exact = exactId(id, server);
  return list.filter((d) => exact ? !sameDevice(d, exact) : d.code !== id);
}

/** 撤销移除：放回原来的位置（按最后连接时间） */
export const restoreDevice = (list: SavedDevice[], d: SavedDevice) =>
  sortDevices([d, ...forgetDevice(list, d)]).slice(0, MAX_DEVICES);

/** 搜索：名字（不分大小写）、服务器或控制码（可以带空格） */
export function matchDevice(d: SavedDevice, query: string, serverName = ""): boolean {
  const q = query.trim().toLowerCase();
  if (!q) return true;
  const digits = q.replace(/\s/g, "");
  return (
    deviceTitle(d).toLowerCase().includes(q) ||
    d.name.toLowerCase().includes(q) ||
    serverName.toLowerCase().includes(q) ||
    (!!d.server && d.server.toLowerCase().includes(q)) ||
    (/^\d+$/.test(digits) && d.code.includes(digits))
  );
}

/** "刚刚" / "5 分钟前" / "3 天前" / 很久以前的写日期 */
export function relativeTime(ms: number, now: number, locale: string): string {
  if (!ms) return "";
  const s = Math.max(0, (now - ms) / 1000);
  const rtf = new Intl.RelativeTimeFormat(locale, { numeric: "auto" });
  if (s < 60) return rtf.format(0, "second");
  if (s < 3600) return rtf.format(-Math.floor(s / 60), "minute");
  if (s < 86400) return rtf.format(-Math.floor(s / 3600), "hour");
  if (s < 86400 * 30) return rtf.format(-Math.floor(s / 86400), "day");
  return new Date(ms).toLocaleDateString(locale);
}

/** 格式化来访记录的本地日期时间 */
export function formatVisitTime(ms: number, locale: string): string {
  if (!ms) return "";
  return new Date(ms).toLocaleString(locale, {
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hour12: false,
  });
}

/** 格式化来访连接时长 */
export function formatVisitDuration(startedAt: number, endedAt: number, isZh: boolean): string {
  const sec = Math.max(0, Math.round((endedAt - startedAt) / 1000));
  if (sec < 60) return isZh ? `${sec} 秒` : `${sec}s`;
  const min = Math.floor(sec / 60);
  const remSec = sec % 60;
  if (min < 60) return isZh ? (remSec > 0 ? `${min} 分 ${remSec} 秒` : `${min} 分钟`) : (remSec > 0 ? `${min}m ${remSec}s` : `${min}m`);
  const hr = Math.floor(min / 60);
  const remMin = min % 60;
  return isZh ? (remMin > 0 ? `${hr} 小时 ${remMin} 分` : `${hr} 小时`) : (remMin > 0 ? `${hr}h ${remMin}m` : `${hr}h`);
}
