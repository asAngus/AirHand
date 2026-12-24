import { common } from '@kit.AbilityKit';
import { deviceInfo, pasteboard } from '@kit.BasicServicesKit';
import { hilog } from '@kit.PerformanceAnalysisKit';
import bridge from 'libairhand_bridge.so';
import { DroppedFile } from '../utils/FileDrop';
import {
  AppSettings,
  ClipboardFileEntry,
  ClipboardOfferState,
  CodeHelper,
  CodecId,
  DisplayInfo,
  formatProblem,
  HostHello,
  MouseMode,
  needsPairingInput,
  PresetId,
  PrivacyState,
  Problem,
  qualityForPreset,
  QualitySettings,
  resumeArrayToHex,
  resumeHexToArray,
  SavedDevice,
  ServerProfile,
  ServerRuntimeState,
  SessionStats,
} from './Types';
import { AirhandStorage, defaultServers, defaultSettings, exportServersJson, ImportedDeviceItem, parseImportedConfig } from './Storage';
import { InputBuilder, RemoteInputEvent } from '../utils/InputProtocol';

const LOG_DOMAIN = 0x0420;
const LOG_TAG = 'AirhandCtl';

interface LearnedTrustWire {
  server: string;
  fp: string;
}

interface ServerHandleChoice {
  serverId: string;
  handle: number;
}

export interface ImportConfigCounts {
  servers: number;
  devices: number;
}

interface LinkSettingsWire {
  server: string;
  fingerprint: string;
  trust?: LearnedTrustWire;
  name: string;
  os: string;
  identity?: string;
}

interface ServerStateWire {
  state: string;
  reason?: Problem;
}

interface ServerEventWire {
  type: string;
  key?: string;
  server?: string;
  fp?: string;
  state?: ServerStateWire;
  code?: number;
}

interface ConnectOptionsWire {
  cmd: string;
  code: string;
  resume: number[] | null;
  hostKey: string | null;
  pairing: string | null;
  settings: QualitySettings;
  audio: boolean;
  privacy: boolean;
  terminal?: boolean;
}

interface SessionInfoWire {
  sid: number;
  hostName?: string;
  hostOs?: string;
  hostKey?: string;
  resume?: number[];
  safety?: string;
}

interface CallResultWire {
  ok?: SessionInfoWire | number | null;
  err?: Problem;
}

interface DropFilesCmdWire {
  cmd: string;
  sid: number;
  files: DroppedFile[];
  downloads?: boolean;
}

interface DropResultWire {
  ok?: boolean;
  err?: Problem;
}

interface SessionEventWire {
  on?: boolean;
  locked?: boolean;
  type: string;
  hostname?: string;
  os?: string;
  version?: string;
  displays?: DisplayInfo[];
  current?: number;
  codecs?: string[];
  platform?: string;
  touch?: boolean;
  fps?: number;
  kbps?: number;
  rttMs?: number;
  width?: number;
  height?: number;
  direct?: boolean;
  stallPct?: number;
  state?: string;
  detail?: string;
  text?: string;
  clip?: number;
  items?: ClipboardFileEntry[];
  reason?: Problem;
  retry?: boolean;
  term?: number;
  token?: string;
  offset?: number;
  resumed?: boolean;
  data?: string;
  bytes?: number;
  code?: number;
  error?: string;
  codec?: number;
  mime?: string;
}

interface FilesListResultWire {
  entries?: ClipboardFileEntry[];
  error?: string;
}

interface FileDownloadResultWire {
  ok?: boolean;
  bytes?: number;
  error?: string;
}

interface CursorMetaWire {
  visible: boolean;
  hasShape: boolean;
  cached: boolean;
  inFrame: boolean;
  slot: number;
  width: number;
  height: number;
  hotX: number;
  hotY: number;
}

interface SimpleCmdWire {
  cmd: string;
  sid: number;
}

interface InputCmdWire {
  cmd: string;
  sid: number;
  events: RemoteInputEvent[];
}

interface SettingsCmdWire {
  cmd: string;
  sid: number;
  settings: QualitySettings;
}

interface DisplayCmdWire {
  cmd: string;
  sid: number;
  index: number;
}

interface AudioCmdWire {
  cmd: string;
  sid: number;
  enabled: boolean;
}

interface PrivacyCmdWire {
  cmd: string;
  sid: number;
  on: boolean;
}

interface ClipboardCmdWire {
  cmd: string;
  sid: number;
  text: string;
}

interface RemoteFilesCmdWire {
  cmd: string;
  sid: number;
  clip: number;
}

interface TerminalSizeWire {
  cols: number;
  rows: number;
}

interface TerminalResumeWire {
  token: string;
  offset: number;
}

interface TerminalOpenCmdWire {
  cmd: string;
  sid: number;
  term: number;
  size: TerminalSizeWire;
  resume: TerminalResumeWire | null;
}

interface TerminalInputCmdWire {
  cmd: string;
  sid: number;
  term: number;
  data: string;
}

interface TerminalResizeCmdWire {
  cmd: string;
  sid: number;
  term: number;
  size: TerminalSizeWire;
}

interface TerminalAckCmdWire {
  cmd: string;
  sid: number;
  term: number;
  offset: number;
}

interface TerminalCloseCmdWire {
  cmd: string;
  sid: number;
  term: number;
}

export type SessionPhase =
  | 'idle'
  | 'connecting'
  | 'live'
  | 'reconnecting'
  | 'waitingHost'
  | 'failed'
  | 'ended'
  | 'closed';

export interface ActiveSessionSnapshot {
  kind: 'desktop' | 'terminal';
  code: string;
  serverId: string;
  handle: number;
  sid: number;
  phase: SessionPhase;
  problem?: Problem;
  hostName: string;
  hostOs: string;
  platform: string;
  safety: string;
  hello?: HostHello;
  stats?: SessionStats;
  decoderInfo: string;
  privacyState?: PrivacyState;
  privacyWanted: boolean;
  audioEnabled: boolean;
  mouseMode: MouseMode;
  mouseLocked: boolean;
  viewOnly?: boolean;
  videoWidth: number;
  videoHeight: number;
  cursorX: number;
  cursorY: number;
  cursorVisible: boolean;
  cursorInFrame: boolean;
  clipboardOffer?: ClipboardOfferState;
  needsPairing: boolean;
}

export interface TerminalListener {
  onOpened: (term: number, offset: number, resumed: boolean) => void;
  onOutput: (term: number, data: string, bytes: number) => void;
  onNote: (text: string) => void;
  onExited: (term: number, exitCode: number | undefined) => void;
  onFailed: (error: string) => void;
  onWindowsMode: (isWindows: boolean) => void;
}

export class AirhandController {
  private static instance: AirhandController = new AirhandController();

  static get(): AirhandController {
    return AirhandController.instance;
  }

  private storage: AirhandStorage = new AirhandStorage();
  private context: common.UIAbilityContext | null = null;
  private initialized: boolean = false;

  private servers: ServerProfile[] = defaultServers();
  private trusts: Record<string, string> = {};
  private identityHex: string = '';
  private devices: SavedDevice[] = [];
  private settings: AppSettings = defaultSettings();

  private handles: Map<string, number> = new Map();
  private serverStates: Map<string, ServerRuntimeState> = new Map();
  private listeners: Set<() => void> = new Set();

  // 当前活动远控或终端会话状态
  private session: ActiveSessionSnapshot | null = null;
  private surfaceId: string = '';
  private reconnectTimer: number = -1;
  private pendingConnectResume: string | undefined = undefined;
  private pendingHostKey: string | undefined = undefined;
  private pendingPairing: string | undefined = undefined;
  private deviceDropBusy: boolean = false;

  // 终端状态
  private termListener: TerminalListener | null = null;
  private termSeq: number = 0;
  private activeTerm: number = 0;
  private termToken: string | undefined = undefined;
  private termReceivedBytes: number = 0;
  private termCols: number = 80;
  private termRows: number = 24;

  init(ctx: common.UIAbilityContext): void {
    this.context = ctx;
    if (!this.initialized) {
      this.initialized = true;
      bridge.init('info,quinn=warn');
      const loaded = this.storage.init(ctx);
      this.servers = loaded.servers;
      this.trusts = loaded.trusts;
      this.identityHex = loaded.identity;
      this.devices = loaded.devices;
      this.settings = loaded.settings;
      this.restartServers();
    }
  }

  shutdown(): void {
    this.disconnectSession();
    this.stopAllServers();
  }

  subscribe(fn: () => void): () => void {
    this.listeners.add(fn);
    return () => {
      this.listeners.delete(fn);
    };
  }

  private notify(): void {
    this.listeners.forEach((fn) => {
      try {
        fn();
      } catch (e) {
      }
    });
  }

  getFilesDir(): string {
    return this.context?.filesDir ?? '/data/storage/el2/base/haps/entry/files';
  }

  getContext(): common.UIAbilityContext | null {
    return this.context;
  }

  getServers(): ServerProfile[] {
    return [...this.servers];
  }

  getServerStates(): ServerRuntimeState[] {
    const out: ServerRuntimeState[] = [];
    for (let i = 0; i < this.servers.length; i++) {
      const s = this.servers[i];
      const st = this.serverStates.get(s.id);
      if (st) {
        out.push(st);
      } else {
        out.push({ serverId: s.id, state: s.enabled ? 'connecting' : 'disconnected' });
      }
    }
    return out;
  }

  getDevices(): SavedDevice[] {
    return [...this.devices];
  }

  getSettings(): AppSettings {
    const copy: AppSettings = {
      preset: this.settings.preset,
      codec: this.settings.codec,
      audio: this.settings.audio,
      privacy: this.settings.privacy,
      mouseMode: this.settings.mouseMode,
      terminalFont: this.settings.terminalFont,
      shortcutOrder: this.settings.shortcutOrder?.slice(),
    };
    return copy;
  }

  updateSettings(next: AppSettings): void {
    this.settings = next;
    this.storage.saveSettings(next);
    this.notify();
  }

  getSession(): ActiveSessionSnapshot | null {
    return this.session;
  }

  checkFingerprint(fp: string): string | null {
    return bridge.checkFingerprint(fp);
  }

  saveServers(next: ServerProfile[]): void {
    this.servers = next.length > 0 ? next : defaultServers();
    this.storage.saveServers(this.servers);
    this.restartServers();
    this.notify();
  }

  exportServers(): string {
    return exportServersJson(this.servers);
  }

  importServers(raw: string, replaceAll: boolean): number {
    return this.importConfig(raw, replaceAll).servers;
  }

  importConfig(raw: string, replaceAll: boolean): ImportConfigCounts {
    const parsed = parseImportedConfig(raw);
    const parsedServers = parsed.servers;
    const parsedDevices = parsed.devices;
    if (parsedServers.length === 0 && parsedDevices.length === 0) {
      return { servers: 0, devices: 0 };
    }

    if (parsedServers.length > 0) {
      if (replaceAll) {
        this.servers = parsedServers;
      } else {
        const merged: ServerProfile[] = [...this.servers];
        for (let i = 0; i < parsedServers.length; i++) {
          const imp = parsedServers[i];
          const idx = merged.findIndex((x) => x.address.trim() === imp.address.trim());
          if (idx >= 0) {
            merged[idx] = {
              id: merged[idx].id,
              name: imp.name || merged[idx].name,
              address: imp.address,
              fingerprint: imp.fingerprint || merged[idx].fingerprint,
              enabled: imp.enabled,
            };
          } else {
            merged.push(imp);
          }
        }
        this.servers = merged;
      }
      this.storage.saveServers(this.servers);
      this.restartServers();
    }

    if (parsedDevices.length > 0) {
      const nextDevices: SavedDevice[] = replaceAll ? [] : [...this.devices];
      const baseTs = Date.now();
      for (let i = 0; i < parsedDevices.length; i++) {
        const item: ImportedDeviceItem = parsedDevices[i];
        const cleanCode = CodeHelper.parse(item.code ?? '');
        if (!cleanCode) {
          continue;
        }
        const srvAddr = (item.server ?? '').trim();
        let resolvedServerId = (item.serverId ?? '').trim();
        if (!resolvedServerId && srvAddr) {
          const byAddr = this.servers.find((s) => s.address.trim() === srvAddr);
          if (byAddr) {
            resolvedServerId = byAddr.id;
          }
        }
        if (!resolvedServerId) {
          const firstEnabled = this.servers.find((s) => s.enabled) ?? this.servers[0];
          resolvedServerId = firstEnabled ? firstEnabled.id : '';
        }
        const displayName = (item.alias ?? '').trim() || (item.name ?? '').trim() || CodeHelper.format(cleanCode);
        const hostOs = (item.hostOs ?? item.os ?? '').trim();
        const hostKey = (item.hostKey ?? item.host_key ?? '').trim() || undefined;
        const resume = (item.resume ?? '').trim() || undefined;
        const mouseMode: MouseMode = item.mouseMode ?? 'touchpad';
        const privacy = item.privacy === true;
        const swapCtrlCommand = item.swapCtrlCommand === true;
        const lastConnectedAt = typeof item.lastConnectedAt === 'number' ? item.lastConnectedAt : (baseTs - i * 1000);

        const existingIdx = nextDevices.findIndex((d) => d.code === cleanCode && d.serverId === resolvedServerId);
        const rec: SavedDevice = {
          code: cleanCode,
          serverId: resolvedServerId,
          name: displayName,
          hostOs,
          hostKey,
          resume,
          mouseMode,
          privacy,
          swapCtrlCommand,
          lastConnectedAt,
        };
        if (existingIdx >= 0) {
          nextDevices[existingIdx] = rec;
        } else {
          nextDevices.push(rec);
        }
      }
      this.devices = nextDevices;
      this.storage.saveDevices(this.devices);
    }

    this.notify();
    return { servers: parsedServers.length, devices: parsedDevices.length };
  }

  renameDevice(code: string, serverId: string, alias: string): void {
    const clean = CodeHelper.parse(code) ?? code;
    const next: SavedDevice[] = [];
    for (let i = 0; i < this.devices.length; i++) {
      const d = this.devices[i];
      if (d.code === clean && d.serverId === serverId) {
        next.push({
          code: d.code,
          serverId: d.serverId,
          name: alias.trim() || d.name,
          hostOs: d.hostOs,
          hostKey: d.hostKey,
          resume: d.resume,
          mouseMode: d.mouseMode,
          privacy: d.privacy,
          swapCtrlCommand: d.swapCtrlCommand,
          lastConnectedAt: d.lastConnectedAt,
        });
      } else {
        next.push(d);
      }
    }
    this.devices = next;
    this.storage.saveDevices(this.devices);
    this.notify();
  }

  removeDevice(code: string, serverId: string): void {
    const clean = CodeHelper.parse(code) ?? code;
    this.devices = this.devices.filter((d) => !(d.code === clean && d.serverId === serverId));
    this.storage.saveDevices(this.devices);
    this.notify();
  }

  private stopAllServers(): void {
    this.handles.forEach((h) => {
      try {
        bridge.ctlStop(h);
      } catch (e) {
      }
    });
    this.handles.clear();
    this.serverStates.clear();
  }

  restartServers(): void {
    this.stopAllServers();
    const modelName = deviceInfo.productModel || 'HarmonyOS Phone';
    for (let i = 0; i < this.servers.length; i++) {
      const srv = this.servers[i];
      if (!srv.enabled) {
        this.serverStates.set(srv.id, { serverId: srv.id, state: 'disconnected' });
        continue;
      }
      const addr = srv.address.trim();
      if (!addr) {
        continue;
      }
      const learnedFp = this.trusts[addr];
      const trustObj: LearnedTrustWire | undefined = learnedFp ? { server: addr, fp: learnedFp } : undefined;
      const cfg: LinkSettingsWire = {
        server: addr,
        fingerprint: srv.fingerprint.trim(),
        trust: trustObj,
        name: modelName,
        os: `HarmonyOS ${deviceInfo.osFullName || '6.0'}`,
        identity: this.identityHex || undefined,
      };
      try {
        const handle = bridge.ctlStart(JSON.stringify(cfg));
        this.handles.set(srv.id, handle);
        this.serverStates.set(srv.id, { serverId: srv.id, state: 'connecting' });
        bridge.ctlStartEventLoop(handle, (evJson: string) => {
          this.handleServerEvent(srv.id, handle, evJson);
        });
      } catch (e) {
        hilog.error(LOG_DOMAIN, LOG_TAG, 'ctlStart failed for %{public}s: %{public}s', addr, JSON.stringify(e));
        this.serverStates.set(srv.id, {
          serverId: srv.id,
          state: 'disconnected',
          reason: { kind: 'failed', detail: String(e) },
        });
      }
    }
  }

  private handleServerEvent(serverId: string, handle: number, evJson: string): void {
    if (this.handles.get(serverId) !== handle) {
      return;
    }
    let ev: ServerEventWire;
    try {
      ev = JSON.parse(evJson) as ServerEventWire;
    } catch (e) {
      return;
    }
    if (ev.type === 'identity' && ev.key) {
      this.identityHex = ev.key;
      this.storage.saveIdentity(ev.key);
      return;
    }
    if (ev.type === 'serverTrust' && ev.server && ev.fp) {
      this.trusts[ev.server] = ev.fp;
      this.storage.saveTrusts(this.trusts);
      return;
    }
    if (ev.type === 'server' && ev.state) {
      const st = ev.state.state === 'connected'
        ? 'connected'
        : ev.state.state === 'disconnected'
          ? 'disconnected'
          : 'connecting';
      this.serverStates.set(serverId, {
        serverId,
        state: st,
        reason: ev.state.reason,
      });
      this.notify();
      return;
    }
    if (ev.type === 'hostOnline' && ev.code !== undefined) {
      const onlineCode = String(ev.code);
      if (
        this.session &&
        this.session.serverId === serverId &&
        this.session.code === onlineCode &&
        (this.session.phase === 'waitingHost' || this.session.phase === 'reconnecting')
      ) {
        this.scheduleReconnect(100);
      }
    }
  }

  pickHandleForServer(preferredServerId?: string): ServerHandleChoice | null {
    if (preferredServerId) {
      const h = this.handles.get(preferredServerId) ?? 0;
      // 控制码和重连凭证都只在原服务器上有效。
      return h > 0 ? { serverId: preferredServerId, handle: h } : null;
    }
    // 优先选择已连接的服务器
    for (let i = 0; i < this.servers.length; i++) {
      const s = this.servers[i];
      if (!s.enabled) continue;
      const st = this.serverStates.get(s.id);
      const h = this.handles.get(s.id) ?? 0;
      if (h > 0 && st?.state === 'connected') {
        return { serverId: s.id, handle: h };
      }
    }
    for (let i = 0; i < this.servers.length; i++) {
      const s = this.servers[i];
      if (!s.enabled) continue;
      const h = this.handles.get(s.id) ?? 0;
      if (h > 0) {
        return { serverId: s.id, handle: h };
      }
    }
    return null;
  }

  async connectSession(
    kind: 'desktop' | 'terminal',
    rawCode: string,
    preferredServerId?: string,
    pairing?: string,
  ): Promise<boolean> {
    const clean = CodeHelper.parse(rawCode);
    if (!clean) {
      return false;
    }
    this.disconnectSession();

    const target = this.pickHandleForServer(preferredServerId);
    if (!target) {
      this.session = {
        kind,
        code: clean,
        serverId: '',
        handle: 0,
        sid: -1,
        phase: 'failed',
        problem: { kind: 'notConnected' },
        hostName: clean,
        hostOs: '',
        platform: '',
        safety: '',
        decoderInfo: '',
        privacyWanted: this.settings.privacy,
        audioEnabled: this.settings.audio,
        mouseMode: this.settings.mouseMode,
        mouseLocked: false,
        videoWidth: 0,
        videoHeight: 0,
        cursorX: 0.5,
        cursorY: 0.5,
        cursorVisible: true,
        cursorInFrame: false,
        needsPairing: false,
      };
      this.notify();
      return false;
    }

    const saved = this.devices.find((d) => d.code === clean && d.serverId === target.serverId);
    this.pendingConnectResume = saved?.resume;
    this.pendingHostKey = saved?.hostKey;
    this.pendingPairing = pairing;

    this.session = {
      kind,
      code: clean,
      serverId: target.serverId,
      handle: target.handle,
      sid: -1,
      phase: 'connecting',
      hostName: saved?.name || CodeHelper.format(clean),
      hostOs: saved?.hostOs || '',
      platform: '',
      safety: '',
      decoderInfo: '',
      privacyWanted: saved?.privacy ?? this.settings.privacy,
      audioEnabled: this.settings.audio,
      mouseMode: saved?.mouseMode ?? this.settings.mouseMode,
      mouseLocked: false,
      videoWidth: 0,
      videoHeight: 0,
      cursorX: 0.5,
      cursorY: 0.5,
      cursorVisible: true,
      cursorInFrame: false,
      needsPairing: false,
    };
    this.termToken = undefined;
    this.termReceivedBytes = 0;
    this.activeTerm = 0;
    this.notify();

    return await this.performConnectAttempt(true);
  }

  private discardResume(sess: ActiveSessionSnapshot): void {
    const expired = this.pendingConnectResume;
    this.pendingConnectResume = undefined;
    if (!expired) return;
    const saved = this.devices.find((d) => d.code === sess.code && d.serverId === sess.serverId);
    if (saved && saved.resume === expired) {
      saved.resume = undefined;
      this.storage.saveDevices(this.devices);
    }
  }

  private canConnect(sess: ActiveSessionSnapshot): boolean {
    return this.session === sess &&
      (sess.phase === 'connecting' || sess.phase === 'waitingHost' || sess.phase === 'reconnecting');
  }

  private async performConnectAttempt(manual: boolean = false): Promise<boolean> {
    const sess = this.session;
    if (!sess || !this.canConnect(sess)) {
      return false;
    }
    const target = this.pickHandleForServer(sess.serverId);
    if (!target) {
      sess.phase = 'reconnecting';
      sess.problem = { kind: 'notConnected' };
      this.notify();
      this.scheduleReconnect(1500);
      return false;
    }
    sess.handle = target.handle;
    sess.serverId = target.serverId;

    const quality = qualityForPreset(this.settings.preset, this.settings.codec);
    const cmd: ConnectOptionsWire = {
      cmd: 'connect',
      code: sess.code,
      resume: resumeHexToArray(this.pendingConnectResume),
      hostKey: this.pendingHostKey ?? null,
      pairing: this.pendingPairing ?? null,
      settings: quality,
      audio: sess.kind === 'desktop' ? sess.audioEnabled : false,
      privacy: sess.kind === 'desktop' ? sess.privacyWanted : false,
      terminal: sess.kind === 'terminal' ? true : undefined,
    };

    try {
      const rawRes = await bridge.ctlCallAsync(target.handle, JSON.stringify(cmd));
      const parsed = JSON.parse(rawRes) as CallResultWire;
      if (!this.canConnect(sess)) {
        // 等待期间已切换或结束会话，释放迟到的连接，不写入当前设备记录。
        const stale = parsed.ok as SessionInfoWire;
        if (stale && typeof stale.sid === 'number') {
          const disc: SimpleCmdWire = { cmd: 'disconnect', sid: stale.sid };
          bridge.ctlCall(target.handle, JSON.stringify(disc));
        }
        return false;
      }
      if (parsed.err) {
        if (parsed.err.kind === 'kicked' || parsed.err.kind === 'codeChanged') {
          this.discardResume(sess);
          // 手动打开设备时，旧凭证被撤销可用原控制码再试一次。自动重连必须停下。
          if (manual && parsed.err.kind === 'kicked' && cmd.resume !== null) {
            return this.performConnectAttempt();
          }
        }
        this.handleConnectError(parsed.err);
        return false;
      }
      const info = parsed.ok as SessionInfoWire;
      if (!info || typeof info.sid !== 'number') {
        this.handleConnectError({ kind: 'failed', detail: 'invalid connect reply' });
        return false;
      }

      this.clearReconnectTimer();
      sess.sid = info.sid;
      sess.phase = 'live';
      sess.problem = undefined;
      sess.needsPairing = false;
      this.pendingPairing = undefined;

      const nextResume = resumeArrayToHex(info.resume) ?? this.pendingConnectResume;
      if (nextResume) {
        this.pendingConnectResume = nextResume;
      }
      if (info.hostKey) {
        this.pendingHostKey = info.hostKey;
      }
      if (info.hostName) {
        sess.hostName = info.hostName;
      }
      if (info.hostOs) {
        sess.hostOs = info.hostOs;
      }
      if (info.safety) {
        sess.safety = info.safety;
      }

      this.upsertSavedDevice(sess, nextResume, this.pendingHostKey);

      bridge.ctlStartSessionLoop(
        sess.handle,
        sess.sid,
        sess.kind === 'desktop' && sess.audioEnabled,
        (evJson: string) => {
          if (sess.sid === info.sid) this.handleSessionEvent(sess, evJson);
        },
        (metaJson: string, rgba: ArrayBuffer | null) => {
          if (sess.sid === info.sid) this.handleCursorUpdate(sess, metaJson, rgba);
        },
      );

      if (sess.kind === 'desktop' && this.surfaceId.length > 0) {
        bridge.ctlAttachSurface(sess.handle, sess.sid, this.surfaceId);
      } else if (sess.kind === 'terminal') {
        this.openRemoteTerminal();
      }
      this.notify();
      return true;
    } catch (e) {
      if (this.session === sess) this.handleConnectError({ kind: 'failed', detail: String(e) });
      return false;
    }
  }

  private handleConnectError(problem: Problem): void {
    const sess = this.session;
    if (!sess || sess.phase === 'closed' || sess.phase === 'ended') {
      return;
    }
    this.clearReconnectTimer();
    sess.problem = problem;
    if (needsPairingInput(problem)) {
      sess.phase = 'failed';
      sess.needsPairing = true;
      this.notify();
      return;
    }
    if (problem.kind === 'offline' || (problem.kind === 'hostOffline' && sess.sid >= 0)) {
      sess.phase = 'waitingHost';
      this.notify();
      this.scheduleReconnect(4000);
      return;
    }
    if (problem.kind === 'invalidCode' || problem.kind === 'codeChanged' || problem.kind === 'kicked' ||
      problem.kind === 'peerIncompatible' || problem.kind === 'codeNotFound' || problem.kind === 'rateLimited') {
      sess.phase = 'failed';
      this.notify();
      return;
    }
    sess.phase = sess.sid >= 0 ? 'reconnecting' : 'failed';
    this.notify();
    if (sess.phase === 'reconnecting') {
      this.scheduleReconnect(1500);
    }
  }

  private scheduleReconnect(delayMs: number): void {
    this.clearReconnectTimer();
    const sess = this.session;
    this.reconnectTimer = setTimeout(() => {
      if (!sess || this.session !== sess || (sess.phase !== 'reconnecting' && sess.phase !== 'waitingHost')) return;
      this.reconnectTimer = -1;
      this.performConnectAttempt();
    }, delayMs);
  }

  private clearReconnectTimer(): void {
    if (this.reconnectTimer !== -1) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = -1;
    }
  }

  private upsertSavedDevice(sess: ActiveSessionSnapshot, resume?: string, hostKey?: string): void {
    const idx = this.devices.findIndex((d) => d.code === sess.code && d.serverId === sess.serverId);
    const next: SavedDevice = {
      code: sess.code,
      serverId: sess.serverId,
      name: sess.hostName,
      hostOs: sess.hostOs,
      hostKey,
      resume,
      mouseMode: sess.mouseMode,
      privacy: sess.privacyWanted,
      swapCtrlCommand: idx >= 0 ? this.devices[idx].swapCtrlCommand : false,
      lastConnectedAt: Date.now(),
    };
    const list = this.devices.filter((d) => !(d.code === sess.code && d.serverId === sess.serverId));
    list.unshift(next);
    if (list.length > 50) {
      list.length = 50;
    }
    this.devices = list;
    this.storage.saveDevices(this.devices);
  }

  disconnectSession(): void {
    this.clearReconnectTimer();
    const sess = this.session;
    if (!sess) {
      return;
    }
    sess.phase = 'closed';
    if (sess.handle > 0 && sess.sid >= 0) {
      try {
        bridge.ctlStopSessionLoop(sess.handle, sess.sid);
        const disc: SimpleCmdWire = { cmd: 'disconnect', sid: sess.sid };
        bridge.ctlCall(sess.handle, JSON.stringify(disc));
      } catch (e) {
      }
    }
    this.session = null;
    this.notify();
  }

  attachSurface(surfaceId: string): void {
    this.surfaceId = surfaceId;
    const sess = this.session;
    if (sess && sess.kind === 'desktop' && sess.phase === 'live' && sess.handle > 0 && sess.sid >= 0) {
      bridge.ctlAttachSurface(sess.handle, sess.sid, surfaceId);
    }
  }

  detachSurface(): void {
    this.surfaceId = '';
    const sess = this.session;
    if (sess && sess.kind === 'desktop' && sess.handle > 0 && sess.sid >= 0) {
      bridge.ctlDetachSurface(sess.handle, sess.sid);
    }
  }

  sendInput(events: RemoteInputEvent[]): void {
    const sess = this.session;
    if (!sess || sess.phase !== 'live' || sess.viewOnly || sess.handle <= 0 || sess.sid < 0 || events.length === 0) {
      return;
    }
    const payload: InputCmdWire = {
      cmd: 'input',
      sid: sess.sid,
      events,
    };
    bridge.ctlCall(sess.handle, JSON.stringify(payload));
  }

  setMouseMode(mode: MouseMode): void {
    if (!this.session) return;
    this.session.mouseMode = mode;
    this.updateDevicePref(this.session.code, this.session.serverId, mode, undefined);
    this.notify();
  }

  setMouseLocked(locked: boolean): void {
    if (!this.session) return;
    this.session.mouseLocked = locked;
    this.notify();
  }

  moveLocalCursor(normX: number, normY: number): void {
    if (!this.session) return;
    this.session.cursorX = Math.max(0, Math.min(1, normX));
    this.session.cursorY = Math.max(0, Math.min(1, normY));
  }

  applyQualityPreset(preset: PresetId, codec?: CodecId): void {
    const nextCodec = codec ?? this.settings.codec;
    this.settings.preset = preset;
    this.settings.codec = nextCodec;
    this.storage.saveSettings(this.settings);
    const sess = this.session;
    if (sess && sess.phase === 'live' && sess.handle > 0 && sess.sid >= 0) {
      const cmd: SettingsCmdWire = {
        cmd: 'settings',
        sid: sess.sid,
        settings: qualityForPreset(preset, nextCodec),
      };
      bridge.ctlCall(sess.handle, JSON.stringify(cmd));
    }
    this.notify();
  }

  switchDisplay(index: number): void {
    const sess = this.session;
    if (!sess || sess.phase !== 'live' || sess.handle <= 0 || sess.sid < 0) return;
    const cmd: DisplayCmdWire = { cmd: 'display', sid: sess.sid, index };
    bridge.ctlCall(sess.handle, JSON.stringify(cmd));
    if (sess.hello) {
      sess.hello.current = index;
    }
    this.notify();
  }

  toggleAudio(on: boolean): void {
    this.settings.audio = on;
    this.storage.saveSettings(this.settings);
    const sess = this.session;
    if (sess && sess.kind === 'desktop') {
      sess.audioEnabled = on;
      if (sess.handle > 0 && sess.sid >= 0) {
        bridge.ctlSetAudioEnabled(sess.handle, sess.sid, on);
        if (sess.phase === 'live') {
          const cmd: AudioCmdWire = { cmd: 'audio', sid: sess.sid, enabled: on };
          bridge.ctlCall(sess.handle, JSON.stringify(cmd));
        }
      }
      this.notify();
    }
  }

  togglePrivacy(on: boolean): void {
    const sess = this.session;
    if (!sess || sess.kind !== 'desktop') return;
    sess.privacyWanted = on;
    this.updateDevicePref(sess.code, sess.serverId, undefined, on);
    if (sess.phase === 'live' && sess.handle > 0 && sess.sid >= 0) {
      const cmd: PrivacyCmdWire = { cmd: 'privacy', sid: sess.sid, on };
      bridge.ctlCall(sess.handle, JSON.stringify(cmd));
    }
    this.notify();
  }

  sendClipboardText(text: string): void {
    const sess = this.session;
    if (!sess || sess.phase !== 'live' || sess.viewOnly || sess.handle <= 0 || sess.sid < 0 || !text) return;
    const cmd: ClipboardCmdWire = { cmd: 'clipboard', sid: sess.sid, text };
    bridge.ctlCall(sess.handle, JSON.stringify(cmd));
  }

  private updateDevicePref(code: string, serverId: string, mode?: MouseMode, privacy?: boolean): void {
    for (let i = 0; i < this.devices.length; i++) {
      const d = this.devices[i];
      if (d.code === code && d.serverId === serverId) {
        if (mode !== undefined) d.mouseMode = mode;
        if (privacy !== undefined) d.privacy = privacy;
        this.storage.saveDevices(this.devices);
        return;
      }
    }
  }

  private handleSessionEvent(sess: ActiveSessionSnapshot, evJson: string): void {
    if (this.session !== sess || sess.phase === 'closed') {
      return;
    }
    let ev: SessionEventWire;
    try {
      ev = JSON.parse(evJson) as SessionEventWire;
    } catch (e) {
      return;
    }

    switch (ev.type) {
      case 'hello': {
        sess.platform = ev.platform ?? '';
        if (ev.hostname) {
          sess.hostName = ev.hostname;
        }
        sess.hello = {
          hostname: ev.hostname ?? '',
          os: ev.os ?? '',
          version: ev.version ?? '',
          displays: ev.displays ?? [],
          current: ev.current ?? 0,
          codecs: ev.codecs ?? [],
          platform: ev.platform ?? '',
          touch: ev.touch ?? false,
        };
        if (this.termListener && ev.platform) {
          this.termListener.onWindowsMode(ev.platform === 'windows');
        }
        this.notify();
        break;
      }
      case 'stats': {
        sess.stats = {
          fps: ev.fps ?? 0,
          kbps: ev.kbps ?? 0,
          rttMs: ev.rttMs,
          width: ev.width ?? 0,
          height: ev.height ?? 0,
          direct: ev.direct ?? false,
          stallPct: ev.stallPct ?? 0,
        };
        if (ev.width && ev.height) {
          sess.videoWidth = ev.width;
          sess.videoHeight = ev.height;
        }
        this.notify();
        break;
      }
      case 'ohosDecoder': {
        if (ev.width && ev.height) {
          sess.videoWidth = ev.width;
          sess.videoHeight = ev.height;
        }
        sess.decoderInfo = `${ev.mime ?? 'h264'} ${ev.width ?? 0}x${ev.height ?? 0}`;
        this.notify();
        break;
      }
      case 'viewOnly': {
        sess.viewOnly = ev.on === true || ev.locked === true;
        this.notify();
        break;
      }
      case 'privacy': {
        const st = (ev.state ?? 'unavailable') as PrivacyState;
        sess.privacyState = st;
        sess.privacyWanted = st === 'on' || st === 'starting';
        this.notify();
        break;
      }
      case 'clipboard': {
        if (ev.text) {
          try {
            const data = pasteboard.createData(pasteboard.MIMETYPE_TEXT_PLAIN, ev.text);
            pasteboard.getSystemPasteboard().setData(data).catch(() => {});
          } catch (e) {
          }
        }
        break;
      }
      case 'clipboardFiles': {
        if (ev.clip !== undefined && ev.items) {
          const clipId = ev.clip;
          const items = ev.items;
          const cmd: RemoteFilesCmdWire = { cmd: 'remoteFiles', sid: sess.sid, clip: clipId };
          bridge.ctlCallAsync(sess.handle, JSON.stringify(cmd)).then((resJson: string) => {
            try {
              const r = JSON.parse(resJson) as CallResultWire;
              if (typeof r.ok === 'number') {
                sess.clipboardOffer = {
                  key: r.ok,
                  items,
                  receivedAt: Date.now(),
                };
                bridge.filesReady(r.ok);
                this.notify();
              }
            } catch (e) {
            }
          }).catch(() => {});
        }
        break;
      }
      case 'closed': {
        const reason = ev.reason;
        const shouldRetry = ev.retry !== false;
        this.clearReconnectTimer();
        if (reason?.kind === 'kicked' || reason?.kind === 'codeChanged') this.discardResume(sess);
        bridge.ctlStopSessionLoop(sess.handle, sess.sid);
        const disc: SimpleCmdWire = { cmd: 'disconnect', sid: sess.sid };
        bridge.ctlCall(sess.handle, JSON.stringify(disc));
        sess.problem = reason;
        if (!shouldRetry || reason?.kind === 'kicked' || reason?.kind === 'codeChanged') {
          sess.phase = 'ended';
          this.notify();
        } else if (reason?.kind === 'offline' || reason?.kind === 'hostOffline') {
          sess.phase = 'waitingHost';
          this.notify();
          this.scheduleReconnect(4000);
        } else {
          sess.phase = 'reconnecting';
          this.notify();
          this.scheduleReconnect(1500);
        }
        break;
      }
      case 'ohosPollEnded': {
        if (sess.phase === 'live') {
          sess.phase = 'reconnecting';
          sess.problem = { kind: 'serverLost', detail: '会话通道断开' };
          this.notify();
          this.scheduleReconnect(1500);
        }
        break;
      }
      case 'terminalOpened': {
        if (ev.term === this.activeTerm) {
          this.termToken = ev.token;
          this.termReceivedBytes = ev.offset ?? 0;
          if (this.termListener) {
            this.termListener.onOpened(ev.term, this.termReceivedBytes, ev.resumed === true);
          }
        }
        break;
      }
      case 'terminalOutput': {
        if (ev.term === this.activeTerm && ev.data !== undefined) {
          const endOffset = ev.bytes ?? this.termReceivedBytes;
          if (endOffset > this.termReceivedBytes) {
            this.termReceivedBytes = endOffset;
          }
          if (this.termListener) {
            this.termListener.onOutput(ev.term, ev.data, endOffset);
          }
        }
        break;
      }
      case 'terminalExited': {
        if (ev.term === this.activeTerm && this.termListener) {
          this.termListener.onExited(ev.term, ev.code);
        }
        break;
      }
      case 'terminalFailed': {
        if (ev.term === this.activeTerm && this.termListener) {
          this.termListener.onFailed(ev.detail || ev.error || '终端启动失败');
        }
        break;
      }
      default:
        break;
    }
  }

  private handleCursorUpdate(sess: ActiveSessionSnapshot, metaJson: string, _rgba: ArrayBuffer | null): void {
    if (this.session !== sess) return;
    try {
      const m = JSON.parse(metaJson) as CursorMetaWire;
      sess.cursorVisible = m.visible;
      sess.cursorInFrame = m.inFrame;
    } catch (e) {
    }
  }

  // ── 远程终端方法 ──
  setTerminalListener(listener: TerminalListener | null): void {
    this.termListener = listener;
  }

  openRemoteTerminal(forceNew: boolean = false): void {
    const sess = this.session;
    if (!sess || sess.kind !== 'terminal' || sess.phase !== 'live' || sess.handle <= 0 || sess.sid < 0) {
      return;
    }
    if (forceNew) {
      this.termToken = undefined;
      this.termReceivedBytes = 0;
    }
    this.termSeq += 1;
    this.activeTerm = this.termSeq;
    const resumeObj: TerminalResumeWire | null = this.termToken
      ? { token: this.termToken, offset: this.termReceivedBytes }
      : null;
    const cmd: TerminalOpenCmdWire = {
      cmd: 'terminalOpen',
      sid: sess.sid,
      term: this.activeTerm,
      size: { cols: this.termCols, rows: this.termRows },
      resume: resumeObj,
    };
    bridge.ctlCall(sess.handle, JSON.stringify(cmd));
  }

  sendTerminalInput(data: string): void {
    const sess = this.session;
    if (!sess || sess.phase !== 'live' || sess.handle <= 0 || sess.sid < 0 || this.activeTerm <= 0) return;
    const cmd: TerminalInputCmdWire = { cmd: 'terminalInput', sid: sess.sid, term: this.activeTerm, data };
    bridge.ctlCall(sess.handle, JSON.stringify(cmd));
  }

  resizeRemoteTerminal(cols: number, rows: number): void {
    this.termCols = Math.max(20, cols);
    this.termRows = Math.max(6, rows);
    const sess = this.session;
    if (!sess || sess.phase !== 'live' || sess.handle <= 0 || sess.sid < 0 || this.activeTerm <= 0) return;
    const cmd: TerminalResizeCmdWire = {
      cmd: 'terminalResize',
      sid: sess.sid,
      term: this.activeTerm,
      size: { cols: this.termCols, rows: this.termRows },
    };
    bridge.ctlCall(sess.handle, JSON.stringify(cmd));
  }

  ackRemoteTerminal(term: number, offset: number): void {
    const sess = this.session;
    if (!sess || sess.phase !== 'live' || sess.handle <= 0 || sess.sid < 0 || term <= 0) return;
    const cmd: TerminalAckCmdWire = { cmd: 'terminalAck', sid: sess.sid, term, offset };
    bridge.ctlCall(sess.handle, JSON.stringify(cmd));
  }

  closeRemoteTerminal(): void {
    const sess = this.session;
    if (!sess || sess.handle <= 0 || sess.sid < 0 || this.activeTerm <= 0) return;
    const cmd: TerminalCloseCmdWire = { cmd: 'terminalClose', sid: sess.sid, term: this.activeTerm };
    bridge.ctlCall(sess.handle, JSON.stringify(cmd));
  }

  // ── 剪贴板文件传输 ──
  async listRemoteDir(key: number, pathSegments: string[]): Promise<ClipboardFileEntry[]> {
    const raw = await bridge.filesListAsync(key, JSON.stringify(pathSegments), false);
    const parsed = JSON.parse(raw) as FilesListResultWire;
    if (parsed.error) {
      throw new Error(parsed.error);
    }
    return parsed.entries ?? [];
  }

  async downloadRemoteFile(
    key: number,
    entry: ClipboardFileEntry,
    destPath: string,
  ): Promise<number> {
    const raw = await bridge.filesDownloadAsync(
      key,
      JSON.stringify(entry.path),
      entry.size,
      entry.mtime ?? -1,
      destPath,
    );
    const res = JSON.parse(raw) as FileDownloadResultWire;
    if (!res.ok) {
      throw new Error(res.error ?? '下载失败');
    }
    return res.bytes ?? entry.size;
  }

  // 拖放共用手机文件通道。后台等待本批文件就绪，不能在 UI 线程上等。
  async dropFiles(handle: number, sid: number, files: DroppedFile[], downloads: boolean = false): Promise<boolean> {
    const sess = this.session;
    if (!downloads && (!sess || sess.handle !== handle || sess.sid !== sid || sess.kind !== 'desktop' ||
      sess.phase !== 'live' || sess.viewOnly)) return false;
    if (files.length === 0) return false;
    const cmd: DropFilesCmdWire = { cmd: 'dropFiles', sid: sid, files: files, downloads: downloads || undefined };
    const raw = await bridge.ctlCallAsync(handle, JSON.stringify(cmd));
    const result = JSON.parse(raw) as DropResultWire;
    if (result.err) throw new Error(formatProblem(result.err));
    return result.ok === true;
  }

  // 首页卡片的文件落盘。临时连接不占用或替换当前会话，也不启动画面、声音、剪贴板轮询。
  async dropFilesToDevice(device: SavedDevice, files: DroppedFile[]): Promise<boolean> {
    if (files.length === 0) return false;
    if (this.deviceDropBusy) throw new Error('已有一批文件正在发送');
    this.deviceDropBusy = true;
    try {
      const saved = this.devices.find((d) => d.code === device.code && d.serverId === device.serverId);
      if (!saved) throw new Error('设备记录已不存在');

      const active = this.session;
      if (active && active.kind === 'desktop' && active.code === saved.code && active.serverId === saved.serverId) {
        if (active.phase !== 'live' || active.viewOnly) throw new Error('目标设备当前是仅观看或不可控制状态');
        if (saved.hostKey && this.pendingHostKey !== saved.hostKey) throw new Error('设备身份已变化，请重新配对');
        if (active.handle > 0 && active.sid >= 0) return await this.dropFiles(active.handle, active.sid, files, true);
        throw new Error('目标设备会话不可用');
      }

      if (!saved.hostKey) throw new Error('请先连接并完成配对，再拖入文件');
      const handle = this.handles.get(saved.serverId) ?? 0;
      const serverState = this.serverStates.get(saved.serverId);
      if (handle <= 0 || serverState?.state !== 'connected') throw new Error('目标设备所在服务器未连接');

      const settings = qualityForPreset('saver', 'h264');
      settings.videoPaused = true;
      const cmd: ConnectOptionsWire = {
        cmd: 'connect',
        code: saved.code,
        resume: resumeHexToArray(saved.resume),
        hostKey: saved.hostKey,
        pairing: null,
        settings: settings,
        audio: false,
        privacy: false,
      };
      let temporarySid: number = -1;
      try {
        const raw = await bridge.ctlCallAsync(handle, JSON.stringify(cmd));
        const result = JSON.parse(raw) as CallResultWire;
        if (result.err) throw new Error(formatProblem(result.err));
        const info = result.ok as SessionInfoWire;
        if (!info || typeof info.sid !== 'number') throw new Error('远端没有建立文件传输会话');
        temporarySid = info.sid;
        if (info.hostKey !== saved.hostKey) throw new Error('设备身份已变化，请重新配对');
        return await this.dropFiles(handle, temporarySid, files, true);
      } finally {
        if (temporarySid >= 0) {
          try {
            const disconnect: SimpleCmdWire = { cmd: 'disconnect', sid: temporarySid };
            bridge.ctlCall(handle, JSON.stringify(disconnect));
          } catch (_) {
          }
        }
      }
    } finally {
      this.deviceDropBusy = false;
    }
  }

  offerLocalFile(fileName: string, localPath: string): string | null {
    const sess = this.session;
    if (!sess || sess.phase !== 'live' || sess.handle <= 0 || sess.sid < 0) {
      return '当前会话未连接';
    }
    const raw = bridge.ctlOfferLocalFile(sess.handle, sess.sid, fileName, localPath);
    try {
      const parsed = JSON.parse(raw) as CallResultWire;
      if (parsed.err) {
        return formatProblem(parsed.err);
      }
      return null;
    } catch (e) {
      return '发送文件失败';
    }
  }
}
