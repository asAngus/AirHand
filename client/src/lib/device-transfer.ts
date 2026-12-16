import type { DeviceFiles, QualitySettings, RoutePolicy, SavedDevice, SessionLink } from "./api";
import type { RemoteSession } from "./session";

type Desktop = Pick<RemoteSession, "server" | "code" | "hostKey" | "mode" | "state" | "saveToDownloads">;
type Link = Pick<SessionLink, "connect" | "command" | "saveToDownloads">;

/** 只复用当前设备的可控制桌面。临时连接禁止换服务器、重新配对或离线排队。 */
export async function sendToDevice(
  device: SavedDevice, batch: DeviceFiles, link: Link, sessions: readonly Desktop[],
  settings: QualitySettings, route: RoutePolicy,
): Promise<"saved" | "pair" | "blocked" | "unconfirmed"> {
  const { server, code, hostKey, resume } = device;
  const matching = sessions.filter((s) => s.server === server && s.code === code && s.state !== "closed");
  const live = matching.find((s) => s.mode === "desktop" && s.state === "live");
  if (live) {
    if (hostKey && live.hostKey !== hostKey) return "pair";
    return await live.saveToDownloads(batch) ? "saved" : "unconfirmed";
  }
  if (matching.some((s) => s.mode === "desktop" || s.mode === "viewOnly")) return "blocked";
  if (!hostKey) return "pair";
  let blocked = false;
  const info = await link.connect(code, {
    server, hostKey, resume, pairing: null, route, audio: false, privacy: false,
    settings: { ...settings, videoPaused: true }, rememberPairing: true,
  }, null, (event) => {
    if (event.type === "closed" || (event.type === "viewOnly" && (event.on || event.locked))) blocked = true;
  }, false);
  try {
    if (blocked) return "blocked";
    if (info.hostKey !== hostKey || (info.server && info.server !== server)) return "pair";
    return await link.saveToDownloads(info.sid, batch) ? "saved" : "unconfirmed";
  } finally {
    await link.command({ cmd: "disconnect", sid: info.sid }).catch(() => {});
  }
}
