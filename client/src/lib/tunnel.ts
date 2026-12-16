// 端口映射会话：不传画面、不开伪终端，利用加密会话通道在本机监听 TCP 端口并转发到对方电脑（或对方内网）的目标端口。
import {
  type SessionTarget,
  toProblem,
  type Command,
  type Platform,
  type Problem,
  type ResumeToken,
  type SavedDevice,
  type SessionEvent,
  type TunnelRuleStatus,
} from "./api";
import { store } from "./store";
import { ConnectionAttempt } from "./connection-attempt";
import type { SessionState } from "./session";

const NO_SERVER_RETRY_MS = 5_000;
const WAIT_CHECK_MS = 60_000;
const MAX_RETRIES = 30;
const GIVE_UP = new Set<Problem["kind"]>([
  "codeNotFound", "rateLimited", "invalidCode", "kicked",
  "hostKeyChanged", "pairingRequired", "pairingFailed", "pairingUnavailable", "peerIncompatible",
  "terminalUnavailable",
]);
const NO_SERVER = new Set<Problem["kind"]>(["notConnected", "serverLost", "serverUnreachable", "consoleLost"]);

export interface TunnelDesiredRule {
  key: string;
  localHost: string;
  localPort: number;
  remoteHost: string;
  remotePort: number;
  enabled: boolean;
  runtimeId: number | null;
  bindError: string | null;
}

let nextId = 1;
let nextRuleKey = 1;

function storageKey(code: string, server: string): string {
  return `airhand.tunnels.${server}::${code}`;
}

export class TunnelSession {
  readonly kind = "tunnel" as const;
  readonly id = `p${nextId++}`;
  readonly code: string;
  readonly server: string;
  private readonly link: SessionTarget["link"];
  state: SessionState = "connecting";
  closedReason: Problem | null = null;
  sid: number | null = null;
  hostName = "";
  hostOs = "";
  hostPlatform: Platform | null = null;
  hostKey: string | null = null;
  safety: string | null = null;
  rttMs: number | null = null;
  retries = 0;
  rememberPairing = false;
  desired: TunnelDesiredRule[] = [];
  liveRules: TunnelRuleStatus[] = [];

  onConnected: ((s: TunnelSession) => void) | null = null;

  version = 0;
  private listeners = new Set<() => void>();
  private readonly codeNum: number;
  private readonly attempt = new ConnectionAttempt();
  private disposed = false;
  private retryTimer: number | undefined;
  private resume: ResumeToken | null = null;
  private pairing: string | null = null;
  private connectedOnce = false;
  private attemptAt = 0;
  private onlineAt = -1;
  private syncing = false;
  private syncQueued = false;

  constructor(
    target: SessionTarget,
    code: string,
    saved?: Pick<SavedDevice, "resume" | "name" | "os" | "hostKey">,
    pairing?: string | null,
    rememberPairing?: boolean,
  ) {
    this.code = code;
    this.codeNum = Number(code.replace(/\D/g, ""));
    this.server = target.server;
    this.link = target.link;
    this.rememberPairing = rememberPairing ?? !!saved;
    if (saved) {
      this.resume = saved.resume;
      this.hostName = saved.name;
      this.hostOs = saved.os;
      this.hostKey = saved.hostKey ?? null;
    }
    this.pairing = pairing ?? null;
    this.loadSavedRules();
  }

  subscribe = (fn: () => void) => {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  };
  getVersion = () => this.version;

  private emit() {
    this.version++;
    for (const l of this.listeners) l();
  }

  private loadSavedRules() {
    try {
      const raw = globalThis.localStorage?.getItem(storageKey(this.code, this.server));
      if (!raw) return;
      const parsed = JSON.parse(raw) as Array<{
        localHost?: string;
        localPort?: number;
        remoteHost?: string;
        remotePort?: number;
        enabled?: boolean;
      }>;
      if (!Array.isArray(parsed)) return;
      this.desired = parsed
        .filter((r) => Number.isInteger(r.remotePort) && (r.remotePort as number) > 0 && (r.remotePort as number) <= 65535)
        .map((r) => ({
          key: `r${nextRuleKey++}`,
          localHost: (r.localHost ?? "127.0.0.1").trim() || "127.0.0.1",
          localPort: Number.isInteger(r.localPort) ? (r.localPort as number) : (r.remotePort as number),
          remoteHost: (r.remoteHost ?? "127.0.0.1").trim() || "127.0.0.1",
          remotePort: r.remotePort as number,
          enabled: r.enabled !== false,
          runtimeId: null,
          bindError: null,
        }));
    } catch {
      // ignore corrupt storage
    }
  }

  private saveRules() {
    try {
      const data = this.desired.map((r) => ({
        localHost: r.localHost,
        localPort: r.localPort,
        remoteHost: r.remoteHost,
        remotePort: r.remotePort,
        enabled: r.enabled,
      }));
      globalThis.localStorage?.setItem(storageKey(this.code, this.server), JSON.stringify(data));
    } catch {
      // ignore storage errors
    }
  }

  private async start(): Promise<void> {
    const gen = this.attempt.begin();
    const onEvent = (ev: SessionEvent) => {
      if (this.attempt.accepts(gen)) this.onEvent(ev);
    };
    this.attemptAt = performance.now();
    let info;
    try {
      info = await this.link.connect(
        this.code,
        {
          resume: this.resume,
          hostKey: this.hostKey,
          pairing: this.pairing,
          server: this.server,
          route: store.get().route,
          settings: { fps: 30, bitrateKbps: 4000, maxShort: 1080, adaptive: true, codec: "h264" },
          audio: false,
          terminal: true,
          rememberPairing: this.rememberPairing,
        },
        null,
        onEvent,
        false,
      );
    } catch (e) {
      if (!this.attempt.accepts(gen) || this.disposed) return;
      throw e;
    } finally {
      this.attempt.finish(gen);
    }
    if (!this.attempt.accepts(gen) || this.disposed) {
      this.command({ cmd: "disconnect", sid: info.sid });
      return;
    }
    this.resume = info.resume;
    this.hostKey = info.hostKey;
    this.safety = info.safety;
    this.pairing = null;
    this.connectedOnce = true;
    this.sid = info.sid;
    this.hostName = info.hostName;
    this.hostOs = info.hostOs;
    this.retries = 0;
    this.closedReason = null;
    this.state = "live";
    for (const r of this.desired) {
      r.runtimeId = null;
      r.bindError = null;
    }
    this.liveRules = [];
    this.emit();
    this.onConnected?.(this);
    void this.syncRules();
  }

  private async connect(): Promise<void> {
    try {
      await this.start();
    } catch (e) {
      if (toProblem(e).kind !== "kicked" || this.resume === null || this.disposed) throw e;
      this.resume = null;
      if (this.connectedOnce) throw e;
      await this.start();
    }
  }

  async open(): Promise<void> {
    try {
      await this.connect();
    } catch (e) {
      const p = toProblem(e);
      if (p.kind !== "hostOffline" || this.disposed) throw e;
      this.scheduleRetry(p);
    }
  }

  get resumeToken(): ResumeToken | null {
    return this.resume;
  }

  private scheduleRetry(reason: Problem | null) {
    if (this.disposed) return;
    this.sid = null;
    this.closedReason = reason;
    for (const r of this.desired) r.runtimeId = null;
    this.liveRules = [];
    clearTimeout(this.retryTimer);
    const kind = reason?.kind;
    let delay: number;
    if (kind === "hostOffline") {
      this.state = "waiting";
      this.retries = 0;
      delay = this.onlineAt >= this.attemptAt ? 0 : WAIT_CHECK_MS;
    } else if (kind && GIVE_UP.has(kind)) {
      this.state = "closed";
      this.emit();
      return;
    } else if (kind && NO_SERVER.has(kind)) {
      this.state = "reconnecting";
      delay = NO_SERVER_RETRY_MS;
    } else {
      if (this.retries >= MAX_RETRIES) {
        this.state = "closed";
        this.emit();
        return;
      }
      this.state = "reconnecting";
      delay = Math.min(1000 * 2 ** Math.min(this.retries, 3), 8000);
      this.retries++;
    }
    this.emit();
    this.retryTimer = window.setTimeout(() => this.retryNow(), delay);
  }

  private retryNow() {
    clearTimeout(this.retryTimer);
    this.retryTimer = undefined;
    if (this.disposed || this.attempt.attempting) return;
    this.connect().catch((e) => this.scheduleRetry(toProblem(e)));
  }

  hostOnline(code: number, server?: string) {
    if (code !== this.codeNum || this.disposed) return;
    if (server && this.server && server !== this.server) return;
    this.onlineAt = performance.now();
    if (this.state === "waiting") this.retryNow();
  }

  serverConnected() {
    const kind = this.closedReason?.kind;
    if (this.state === "waiting" || (this.state === "reconnecting" && kind && NO_SERVER.has(kind))) this.retryNow();
  }

  pairWith(code: string, remember?: boolean) {
    this.reconnect(code, remember);
  }

  reconnect(pairing?: string, rememberPairing?: boolean) {
    if (this.disposed) return;
    if (pairing !== undefined) this.pairing = pairing;
    if (rememberPairing !== undefined) this.rememberPairing = rememberPairing;
    if (this.closedReason?.kind === "hostKeyChanged") this.hostKey = null;
    if (this.closedReason?.kind === "kicked") this.resume = null;
    clearTimeout(this.retryTimer);
    this.retryTimer = undefined;
    this.state = "connecting";
    this.closedReason = null;
    this.retries = 0;
    this.emit();
    if (!this.attempt.attempting) {
      this.connect().catch((e) => this.scheduleRetry(toProblem(e)));
    }
  }

  private onEvent(ev: SessionEvent) {
    if (this.disposed) return;
    switch (ev.type) {
      case "hello":
        this.hostName = ev.hostname || this.hostName;
        this.hostOs = ev.os || this.hostOs;
        this.hostPlatform = ev.platform;
        this.emit();
        break;
      case "stats":
        this.rttMs = ev.rttMs;
        this.emit();
        break;
      case "tunnelState":
        this.liveRules = ev.rules;
        this.emit();
        break;
      case "closed":
        this.attempt.invalidate();
        if (ev.retry) {
          this.scheduleRetry(ev.reason);
        } else {
          clearTimeout(this.retryTimer);
          this.sid = null;
          this.liveRules = [];
          this.closedReason = ev.reason;
          if (ev.reason.kind === "codeChanged" || ev.reason.kind === "kicked") this.resume = null;
          this.state = "closed";
          this.emit();
        }
        break;
    }
  }

  private command(c: Command) {
    void this.link.command(c).catch(() => {});
  }

  /** 添加一条端口映射规则并立即绑定监听 */
  async addRule(input: {
    localHost?: string;
    localPort: number;
    remoteHost?: string;
    remotePort: number;
  }): Promise<string | null> {
    const localHost = (input.localHost ?? "127.0.0.1").trim() || "127.0.0.1";
    const remoteHost = (input.remoteHost ?? "127.0.0.1").trim() || "127.0.0.1";
    const localPort = Math.trunc(input.localPort);
    const remotePort = Math.trunc(input.remotePort);
    if (!Number.isInteger(remotePort) || remotePort < 1 || remotePort > 65535) {
      return "remote port must be 1..65535";
    }
    if (!Number.isInteger(localPort) || localPort < 0 || localPort > 65535) {
      return "local port must be 0..65535";
    }
    const rule: TunnelDesiredRule = {
      key: `r${nextRuleKey++}`,
      localHost,
      localPort,
      remoteHost,
      remotePort,
      enabled: true,
      runtimeId: null,
      bindError: null,
    };
    this.desired = [...this.desired, rule];
    this.saveRules();
    this.emit();
    await this.syncRules();
    return rule.bindError;
  }

  async toggleRule(key: string) {
    const rule = this.desired.find((r) => r.key === key);
    if (!rule) return;
    rule.enabled = !rule.enabled;
    rule.bindError = null;
    this.saveRules();
    this.emit();
    await this.syncRules();
  }

  async removeRule(key: string) {
    const rule = this.desired.find((r) => r.key === key);
    if (!rule) return;
    this.desired = this.desired.filter((r) => r.key !== key);
    this.saveRules();
    if (rule.runtimeId !== null && this.sid !== null && this.link.tunnelRemove) {
      const sid = this.sid;
      const id = rule.runtimeId;
      this.liveRules = this.liveRules.filter((r) => r.id !== id);
      await this.link.tunnelRemove(sid, id).catch(() => {});
    }
    this.emit();
    await this.syncRules();
  }

  private async syncRules() {
    if (this.syncing) {
      this.syncQueued = true;
      return;
    }
    this.syncing = true;
    try {
      do {
        this.syncQueued = false;
        const sid = this.sid;
        if (this.disposed || this.state !== "live" || sid === null || !this.link.tunnelAdd || !this.link.tunnelRemove) {
          break;
        }
        for (const r of this.desired) {
          if (this.sid !== sid || this.disposed) break;
          if (!r.enabled && r.runtimeId !== null) {
            const id = r.runtimeId;
            r.runtimeId = null;
            await this.link.tunnelRemove(sid, id).catch(() => {});
            this.liveRules = this.liveRules.filter((lr) => lr.id !== id);
          } else if (r.enabled && r.runtimeId === null && r.bindError === null) {
            try {
              const status = await this.link.tunnelAdd(sid, {
                localHost: r.localHost,
                localPort: r.localPort,
                remoteHost: r.remoteHost,
                remotePort: r.remotePort,
              });
              r.runtimeId = status.id;
              r.localPort = status.localPort;
              r.bindError = null;
              this.saveRules();
            } catch (e) {
              const p = toProblem(e);
              r.bindError = "detail" in p && p.detail ? p.detail : p.kind;
            }
          }
        }
        this.emit();
      } while (this.syncQueued);
    } finally {
      this.syncing = false;
    }
  }

  liveStatusOf(rule: TunnelDesiredRule): TunnelRuleStatus | null {
    if (rule.runtimeId === null) return null;
    return this.liveRules.find((r) => r.id === rule.runtimeId) ?? null;
  }

  /** 是否在当前画面可见（Port Mapping 无视频流） */
  setVisible(_v: boolean) {}
  setForeground(_v: boolean) {}
  focus() {}

  dispose() {
    if (this.disposed) return;
    this.disposed = true;
    this.attempt.invalidate();
    this.state = "closed";
    clearTimeout(this.retryTimer);
    if (this.sid !== null) {
      this.command({ cmd: "disconnect", sid: this.sid });
    }
    this.sid = null;
    this.listeners.clear();
  }
}
