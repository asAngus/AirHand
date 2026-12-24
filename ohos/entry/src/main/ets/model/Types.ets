export type CodecId = 'h264' | 'h265' | 'av1';

export type PresetId = 'saver' | 'balanced' | 'smooth' | 'hd' | 'native';

export type MouseMode = 'touchpad' | 'direct' | 'touch';

export type PrivacyState = 'unavailable' | 'notAllowed' | 'off' | 'starting' | 'on' | 'failed';

export interface ServerProfile {
  id: string;
  name: string;
  address: string;
  fingerprint: string;
  enabled: boolean;
}

export interface QualitySettings {
  fps: number;
  bitrateKbps: number;
  maxShort: number;
  adaptive: boolean;
  codec: CodecId;
  videoPaused?: boolean;
}

export interface PresetDef {
  id: PresetId;
  label: string;
  fps: number;
  bitrateKbps: number;
  maxShort: number;
}

export const QUALITY_PRESETS: PresetDef[] = [
  { id: 'saver', label: '省流 720p', fps: 24, bitrateKbps: 1200, maxShort: 720 },
  { id: 'balanced', label: '均衡 1080p', fps: 30, bitrateKbps: 4000, maxShort: 1080 },
  { id: 'smooth', label: '流畅 60帧', fps: 60, bitrateKbps: 8000, maxShort: 1080 },
  { id: 'hd', label: '高清 1440p', fps: 60, bitrateKbps: 16000, maxShort: 1440 },
  { id: 'native', label: '原画 60帧', fps: 60, bitrateKbps: 30000, maxShort: 0 },
];

export function qualityForPreset(presetId: PresetId, codec: CodecId): QualitySettings {
  const found = QUALITY_PRESETS.find((p) => p.id === presetId) ?? QUALITY_PRESETS[1];
  return {
    fps: found.fps,
    bitrateKbps: found.bitrateKbps,
    maxShort: found.maxShort,
    adaptive: true,
    codec,
  };
}

export interface SavedDevice {
  code: string;
  serverId: string;
  name: string;
  hostOs: string;
  hostKey?: string;
  resume?: string;
  mouseMode: MouseMode;
  privacy: boolean;
  swapCtrlCommand: boolean;
  lastConnectedAt: number;
}

export interface AppSettings {
  preset: PresetId;
  codec: CodecId;
  audio: boolean;
  privacy: boolean;
  mouseMode: MouseMode;
  terminalFont: number;
  shortcutOrder?: string[];
}

export interface Problem {
  kind: string;
  detail?: string;
  peer?: number;
  ours?: number;
}

export interface ServerRuntimeState {
  serverId: string;
  state: 'connecting' | 'connected' | 'disconnected';
  reason?: Problem;
}

export interface DisplayInfo {
  index: number;
  name: string;
  width: number;
  height: number;
  primary: boolean;
}

export interface HostHello {
  hostname: string;
  os: string;
  version: string;
  displays: DisplayInfo[];
  current: number;
  codecs: string[];
  platform: string;
  touch: boolean;
}

export interface SessionStats {
  fps: number;
  kbps: number;
  rttMs?: number;
  width: number;
  height: number;
  direct: boolean;
  stallPct: number;
}

export interface ClipboardFileEntry {
  path: string[];
  kind: 'file' | 'dir' | 'symlink';
  size: number;
  mtime?: number;
}

export interface ClipboardOfferState {
  key: number;
  items: ClipboardFileEntry[];
  receivedAt: number;
}

export class CodeHelper {
  static parse(input: string): string | null {
    const digits = input.replace(/[\s-]/g, '');
    if (digits.length !== 6 || !/^[1-9]\d{5}$/.test(digits)) {
      return null;
    }
    return digits;
  }

  static format(code: string): string {
    const clean = code.replace(/[\s-]/g, '');
    if (clean.length === 6) {
      return `${clean.slice(0, 3)} ${clean.slice(3)}`;
    }
    return code;
  }
}

export function resumeArrayToHex(arr?: number[]): string | undefined {
  if (!arr || arr.length !== 16) {
    return undefined;
  }
  return arr.map((b) => (b & 0xff).toString(16).padStart(2, '0')).join('');
}

export function resumeHexToArray(hex?: string): number[] | null {
  if (!hex || hex.length !== 32) {
    return null;
  }
  const out: number[] = [];
  for (let i = 0; i < 32; i += 2) {
    const v = parseInt(hex.slice(i, i + 2), 16);
    if (Number.isNaN(v)) {
      return null;
    }
    out.push(v);
  }
  return out;
}

export function formatProblem(p?: Problem): string {
  if (!p) {
    return '连接失败';
  }
  switch (p.kind) {
    case 'invalidCode':
      return '控制码格式不正确（6 位数字）';
    case 'offline':
    case 'hostOffline':
      return '对方当前不在线';
    case 'codeNotFound':
      return '控制码不存在或对方当前不在线';
    case 'rateLimited':
      return '尝试过于频繁，请稍后再试';
    case 'notConnected':
      return '尚未连上中转服务器';
    case 'pairingRequired':
      return '需要对方的一次性配对码';
    case 'pairingFailed':
      return '配对码错误，请核对后重试';
    case 'pairingUnavailable':
      return '对方未开启配对码或暂不可用';
    case 'hostKeyChanged':
      return '对方设备公钥已变更（可能重装过系统），需输入配对码重新信任';
    case 'codeChanged':
      return '对方的控制码已更换';
    case 'kicked':
      return '连接已被对方断开，可从首页手动重连';
    case 'busy':
      return '对方正在被其他设备控制，不允许同时接入';
    case 'peerIncompatible':
      return '双方协议版本不兼容，请升级到最新版本';
    case 'tls':
      return `服务器证书校验失败${p.detail ? `：${p.detail}` : ''}`;
    case 'timeout':
      return '连接超时，请检查网络或服务器地址';
    default:
      return p.detail ? `${p.kind}: ${p.detail}` : p.kind;
  }
}

export function needsPairingInput(p?: Problem): boolean {
  if (!p) {
    return false;
  }
  return (
    p.kind === 'pairingRequired' ||
    p.kind === 'pairingFailed' ||
    p.kind === 'pairingUnavailable' ||
    p.kind === 'hostKeyChanged'
  );
}
