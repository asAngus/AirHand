import type { Backend, SavedDevice } from "./api";

type Device = Pick<SavedDevice, "server" | "code" | "hostKey">;
export type Preview = { src: string; capturedAt: number };
type Stored = { jpeg: string; capturedAt: number };
const display = (p: Stored): Preview => ({ src: "data:image/jpeg;base64," + p.jpeg, capturedAt: p.capturedAt });

// 控制码会回收，也可能在另一个中转重复。未确认公钥的旧记录不关联任何画面。
export function previewKey(device: Device): string | null {
  return device.server && device.hostKey && device.code
    ? JSON.stringify([device.server, device.code, device.hostKey]) : null;
}

interface Slot {
  value: Preview | null;
  loaded: boolean;
  revision: number;
  pending: Promise<void>;
}

export class PreviewCache {
  private entries = new Map<string, Slot>();
  private listeners = new Set<() => void>();
  private disk?: Backend["previews"];

  constructor(disk?: Backend["previews"]) { this.disk = disk; }

  subscribe = (fn: () => void) => {
    this.listeners.add(fn);
    return () => { this.listeners.delete(fn); };
  };

  private emit() { for (const fn of this.listeners) fn(); }

  get(key: string | null) { return key ? this.entries.get(key)?.value ?? null : null; }

  private slot(key: string) {
    let slot = this.entries.get(key);
    if (!slot) {
      slot = { value: null, loaded: false, revision: 0, pending: Promise.resolve() };
      this.entries.set(key, slot);
    }
    return slot;
  }

  async load(key: string) {
    const slot = this.slot(key);
    if (!this.disk || slot.loaded) return;
    slot.loaded = true;
    const revision = slot.revision;
    const saved = await this.disk.load(key).catch(() => null);
    if (!saved || slot.revision !== revision || this.entries.get(key) !== slot) return;
    slot.value = display(saved);
    this.emit();
  }

  // 编码帧和磁盘 IO 都异步。删除、换机、用户手动选择的更新帧优先于晚到的旧帧。
  async capture(key: string, frame: () => Promise<string | null>) {
    const slot = this.slot(key);
    const revision = ++slot.revision;
    const jpeg = await frame();
    if (!jpeg || revision !== slot.revision || this.entries.get(key) !== slot) return false;
    const capturedAt = Date.now();
    const write = slot.pending.then(() => this.disk?.save(key, jpeg));
    slot.pending = write.catch(() => {});
    await write;
    if (revision !== slot.revision) return false;
    slot.loaded = true;
    slot.value = display({ jpeg, capturedAt });
    this.emit();
    return true;
  }

  async clear(key: string, forget = false) {
    const slot = this.slot(key);
    const revision = ++slot.revision;
    slot.loaded = true;
    slot.value = null;
    this.emit();
    const write = slot.pending.then(() => this.disk?.save(key, null));
    slot.pending = write.catch(() => {});
    try {
      await write;
      if (forget && slot.revision === revision) this.entries.delete(key);
    } catch {
      if (slot.revision === revision) {
        slot.loaded = false;
        await this.load(key);
      }
      console.warn("Unable to clear local device preview");
    }
  }
}

export function previewSize(width: number, height: number) {
  if (!(width > 0 && height > 0 && Number.isFinite(width) && Number.isFinite(height))) return null;
  const scale = Math.min(1, 480 / width, 270 / height);
  return { width: Math.max(1, Math.round(width * scale)), height: Math.max(1, Math.round(height * scale)) };
}

export function canvasPreview(canvas: HTMLCanvasElement): string | null {
  const size = previewSize(canvas.width, canvas.height);
  if (!size) return null;
  // 原 canvas 已经移交给 Worker。只在小画布上编码，不读回原始分辨率像素。
  const small = document.createElement("canvas");
  small.width = size.width;
  small.height = size.height;
  const ctx = small.getContext("2d", { alpha: false });
  if (!ctx) return null;
  ctx.imageSmoothingQuality = "high";
  ctx.drawImage(canvas, 0, 0, size.width, size.height);
  const data = small.toDataURL("image/jpeg", 0.78);
  const prefix = "data:image/jpeg;base64,";
  return data.startsWith(prefix) ? data.slice(prefix.length) : null;
}
