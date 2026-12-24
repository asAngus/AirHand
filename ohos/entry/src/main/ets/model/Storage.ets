import { preferences } from '@kit.ArkData';
import { Context } from '@kit.AbilityKit';
import { AppSettings, SavedDevice, ServerProfile } from './Types';

const STORE_NAME = 'airhand_ohos_prefs';
const KEY_SERVERS = 'servers_json';
const KEY_TRUSTS = 'server_trusts_json';
const KEY_IDENTITY = 'identity_hex';
const KEY_DEVICES = 'saved_devices_json';
const KEY_SETTINGS = 'app_settings_json';

export const DEFAULT_SERVER_ADDRESS = '39.105.40.56:4433';
export const DEFAULT_SERVER_FP = '5c1e5ad85089bfa938b8b7f5008076c42ad6dfe3aee5e623300ef93d0efa8fbe';

export function defaultServers(): ServerProfile[] {
  return [
    {
      id: 'default-relay',
      name: '默认中转',
      address: DEFAULT_SERVER_ADDRESS,
      fingerprint: DEFAULT_SERVER_FP,
      enabled: true,
    },
  ];
}

export function defaultSettings(): AppSettings {
  return {
    preset: 'balanced',
    codec: 'h264',
    audio: true,
    privacy: false,
    mouseMode: 'touchpad',
    terminalFont: 13,
  };
}

export interface PersistedState {
  servers: ServerProfile[];
  trusts: Record<string, string>;
  identity: string;
  devices: SavedDevice[];
  settings: AppSettings;
}

export class AirhandStorage {
  private pref: preferences.Preferences | null = null;

  init(ctx: Context): PersistedState {
    this.pref = preferences.getPreferencesSync(ctx, { name: STORE_NAME });
    const serversRaw = this.pref.getSync(KEY_SERVERS, '') as string;
    const trustsRaw = this.pref.getSync(KEY_TRUSTS, '') as string;
    const identity = this.pref.getSync(KEY_IDENTITY, '') as string;
    const devicesRaw = this.pref.getSync(KEY_DEVICES, '') as string;
    const settingsRaw = this.pref.getSync(KEY_SETTINGS, '') as string;

    let servers = defaultServers();
    if (serversRaw.length > 0) {
      try {
        const parsed = JSON.parse(serversRaw) as ServerProfile[];
        if (Array.isArray(parsed) && parsed.length > 0) {
          servers = parsed;
        }
      } catch (e) {
      }
    }

    let trusts: Record<string, string> = {};
    if (trustsRaw.length > 0) {
      try {
        const parsed = JSON.parse(trustsRaw) as Record<string, string>;
        if (parsed && typeof parsed === 'object') {
          trusts = parsed;
        }
      } catch (e) {
      }
    }

    let devices: SavedDevice[] = [];
    if (devicesRaw.length > 0) {
      try {
        const parsed = JSON.parse(devicesRaw) as SavedDevice[];
        if (Array.isArray(parsed)) {
          devices = parsed;
        }
      } catch (e) {
      }
    }

    let settings = defaultSettings();
    if (settingsRaw.length > 0) {
      try {
        const parsed = JSON.parse(settingsRaw) as AppSettings;
        settings = {
          preset: parsed.preset ?? 'balanced',
          codec: parsed.codec ?? 'h264',
          audio: parsed.audio ?? true,
          privacy: parsed.privacy ?? false,
          mouseMode: parsed.mouseMode ?? 'touchpad',
          terminalFont: parsed.terminalFont ?? 13,
          shortcutOrder: Array.isArray(parsed.shortcutOrder) ? parsed.shortcutOrder : undefined,
        };
      } catch (e) {
      }
    }

    return { servers, trusts, identity, devices, settings };
  }

  saveServers(servers: ServerProfile[]): void {
    this.putString(KEY_SERVERS, JSON.stringify(servers));
  }

  saveTrusts(trusts: Record<string, string>): void {
    this.putString(KEY_TRUSTS, JSON.stringify(trusts));
  }

  saveIdentity(identity: string): void {
    this.putString(KEY_IDENTITY, identity);
  }

  saveDevices(devices: SavedDevice[]): void {
    this.putString(KEY_DEVICES, JSON.stringify(devices));
  }

  saveSettings(settings: AppSettings): void {
    this.putString(KEY_SETTINGS, JSON.stringify(settings));
  }

  private putString(key: string, value: string): void {
    if (!this.pref) {
      return;
    }
    try {
      this.pref.putSync(key, value);
      this.pref.flush().catch(() => {});
    } catch (e) {
    }
  }
}

interface ImportedServerItem {
  id?: string;
  name?: string;
  address?: string;
  fingerprint?: string;
  enabled?: boolean;
}

export interface ImportedDeviceItem {
  code?: string;
  name?: string;
  alias?: string;
  hostOs?: string;
  os?: string;
  hostKey?: string;
  host_key?: string;
  resume?: string;
  server?: string;
  serverId?: string;
  mouseMode?: 'touchpad' | 'direct' | 'touch';
  privacy?: boolean;
  swapCtrlCommand?: boolean;
  lastConnectedAt?: number;
}

export interface ImportedConfigResult {
  servers: ServerProfile[];
  devices: ImportedDeviceItem[];
}

interface ExportedServerPayload {
  version: number;
  servers: ImportedServerItem[];
  devices?: ImportedDeviceItem[];
}

export function exportServersJson(servers: ServerProfile[]): string {
  const list: ImportedServerItem[] = [];
  for (let i = 0; i < servers.length; i++) {
    const s = servers[i];
    const item: ImportedServerItem = {
      name: s.name,
      address: s.address,
      fingerprint: s.fingerprint,
      enabled: s.enabled,
    };
    list.push(item);
  }
  const payload: ExportedServerPayload = {
    version: 1,
    servers: list,
  };
  return JSON.stringify(payload, null, 2);
}

export function parseImportedConfig(raw: string): ImportedConfigResult {
  const trimmed = raw.trim();
  if (!trimmed) {
    return { servers: [], devices: [] };
  }
  if (trimmed.startsWith('{') || trimmed.startsWith('[')) {
    let items: ImportedServerItem[] = [];
    let devices: ImportedDeviceItem[] = [];
    if (trimmed.startsWith('[')) {
      items = JSON.parse(trimmed) as ImportedServerItem[];
    } else {
      const obj = JSON.parse(trimmed) as ExportedServerPayload;
      if (Array.isArray(obj.servers)) {
        items = obj.servers;
      }
      if (Array.isArray(obj.devices)) {
        devices = obj.devices;
      }
    }
    const servers: ServerProfile[] = [];
    for (let idx = 0; idx < items.length; idx++) {
      const item = items[idx];
      const addr = (item.address ?? '').trim();
      if (!addr) {
        continue;
      }
      servers.push({
        id: (item.id ?? '').trim() || `srv-${Date.now()}-${idx}`,
        name: item.name ?? '',
        address: addr,
        fingerprint: item.fingerprint ?? '',
        enabled: item.enabled !== false,
      });
    }
    return { servers, devices };
  }

  const servers: ServerProfile[] = [];
  const devices: ImportedDeviceItem[] = [];
  if (trimmed.includes('[[servers]]') || trimmed.includes('[[device]]') || trimmed.includes('server =')) {
    const serverBlocks = trimmed.split(/\[\[servers\]\]/g);
    for (let idx = 1; idx < serverBlocks.length; idx++) {
      const blk = serverBlocks[idx].split(/\[\[/)[0].split(/\n\[[^\[]/)[0];
      const addrMatch = /(?:address|server)\s*=\s*"([^"]+)"/.exec(blk);
      if (!addrMatch) {
        continue;
      }
      const idMatch = /id\s*=\s*"([^"]*)"/.exec(blk);
      const nameMatch = /name\s*=\s*"([^"]*)"/.exec(blk);
      const fpMatch = /(?:fingerprint|server_fp)\s*=\s*"([^"]*)"/.exec(blk);
      const enMatch = /enabled\s*=\s*(true|false)/.exec(blk);
      servers.push({
        id: idMatch && idMatch[1].trim() ? idMatch[1].trim() : `srv-${Date.now()}-${idx}`,
        name: nameMatch ? nameMatch[1] : '',
        address: addrMatch[1].trim(),
        fingerprint: fpMatch ? fpMatch[1].trim() : '',
        enabled: enMatch ? enMatch[1] === 'true' : true,
      });
    }
    const deviceBlocks = trimmed.split(/\[\[device\]\]/g);
    for (let idx = 1; idx < deviceBlocks.length; idx++) {
      const blk = deviceBlocks[idx].split(/\[\[/)[0].split(/\n\[[^\[]/)[0];
      const codeMatch = /code\s*=\s*"([^"]+)"/.exec(blk);
      if (!codeMatch) {
        continue;
      }
      const nameMatch = /name\s*=\s*"([^"]*)"/.exec(blk);
      const aliasMatch = /alias\s*=\s*"([^"]*)"/.exec(blk);
      const osMatch = /os\s*=\s*"([^"]*)"/.exec(blk);
      const hostKeyMatch = /host_key\s*=\s*"([^"]*)"/.exec(blk);
      const serverMatch = /server\s*=\s*"([^"]*)"/.exec(blk);
      const privMatch = /privacy\s*=\s*(true|false)/.exec(blk);
      const swapMatch = /swap_ctrl_command\s*=\s*(true|false)/.exec(blk);
      devices.push({
        code: codeMatch[1].trim(),
        name: nameMatch ? nameMatch[1] : '',
        alias: aliasMatch ? aliasMatch[1] : undefined,
        os: osMatch ? osMatch[1] : '',
        hostKey: hostKeyMatch ? hostKeyMatch[1].trim() : undefined,
        server: serverMatch ? serverMatch[1].trim() : undefined,
        privacy: privMatch ? privMatch[1] === 'true' : false,
        swapCtrlCommand: swapMatch ? swapMatch[1] === 'true' : false,
      });
    }
    return { servers, devices };
  }

  const lines = trimmed.split(/\r?\n/);
  for (let idx = 0; idx < lines.length; idx++) {
    const clean = lines[idx].trim();
    if (!clean || clean.startsWith('#')) {
      continue;
    }
    const parts = clean.split(',').map((p: string) => p.trim());
    if (parts.length === 1) {
      servers.push({
        id: `srv-${Date.now()}-${idx}`,
        name: '',
        address: parts[0],
        fingerprint: '',
        enabled: true,
      });
    } else {
      servers.push({
        id: `srv-${Date.now()}-${idx}`,
        name: parts[0],
        address: parts[1],
        fingerprint: parts[2] ?? '',
        enabled: true,
      });
    }
  }
  return { servers, devices };
}

export function parseImportedServers(raw: string): ServerProfile[] {
  return parseImportedConfig(raw).servers;
}
