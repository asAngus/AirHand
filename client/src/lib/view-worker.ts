// 单个会话专属的解码与渲染 Worker（见 console.ts / console-worker.ts）：
// 每个远控桌面会话独占一个 Worker 线程，运行 WebCodecs VideoDecoder、OffscreenCanvas 绘制、
// 画面增强（WebGL）、AvSync 与音频/麦克风处理；网络包通过 MessagePort 以零拷贝方式直接从 console-worker 转入。
import type { CameraState, Codec } from "./api";
import { ScreenOutput } from "./usb-video";
import { AudioStream } from "./audio-decoder";
import { AvSync, type AvSyncStats } from "./avsync";
import type { Area, EnhanceLevel } from "./enhance";
import * as media from "./media";
import { MicEncoder } from "./mic-encoder";
import { VideoPlayer } from "./video";
import { supportedWebDecoders } from "./codec";
import { installRiv } from "./riv";
import type { RivBackend } from "./riv-module";

declare const self: DedicatedWorkerGlobalScope;

export type ToViewWorker =
  | { t: "init"; id: number; canvas: OffscreenCanvas; port: MessagePort }
  | { t: "canvas"; stream: number; canvas: OffscreenCanvas; firstSeq?: number }
  | { t: "sync"; on: boolean }
  | { t: "audio"; port: MessagePort | null }
  | { t: "mic"; port: MessagePort | null }
  | { t: "clock"; hostUs: number; at: number; appliedMs: number }
  | { t: "keyframe" }
  | { t: "layout"; stream: number; area: Area | null; enhance: EnhanceLevel }
  | { t: "dispose" };

export type FromViewWorker =
  | { t: "size"; id: number; stream: number; w: number; h: number; firstSeq?: number }
  | { t: "rivDecoders"; id: number; codecs: Codec[] }
  | { t: "undecodable"; id: number; codec: Codec; rivVideo?: Codec }
  | { t: "recovered"; id: number }
  | { t: "screenOutput"; id: number; generation: number; state: CameraState }
  | { t: "stats"; id: number; decodeMs: number; sync: AvSyncStats };

export type PortToView = { t: "pkt"; buf: ArrayBuffer } | { t: "reset" }
  | { t: "riv"; backend: RivBackend }
  | { t: "screenOutput"; generation: number; url?: string };

export type PortFromView = { t: "keyframe"; stream: number } | { t: "mic"; pkt: Uint8Array };

interface Screen {
  video: VideoPlayer;
  seen: boolean;
  firstSeq?: number;
}

const STATS_MS = 1000;

let viewId = 0;
let output: ScreenOutput | null = null;
let mediaPort: MessagePort | null = null;
const sync = new AvSync();
const audio = new AudioStream();
const screens = new Map<number, Screen>();

const mic = new MicEncoder((pkt) => {
  if (!mediaPort) return;
  const copy = new Uint8Array(pkt);
  mediaPort.postMessage({ t: "mic", pkt: copy } satisfies PortFromView, [copy.buffer]);
});

function postMain(m: FromViewWorker) {
  self.postMessage(m);
}

function updateSync() {
  const extra = sync.update(performance.now());
  if (extra !== null) audio.setExtraDelay(extra);
}

function addCanvas(stream: number, canvas: OffscreenCanvas, firstSeq?: number) {
  screens.get(stream)?.video.dispose();
  const video = new VideoPlayer({
    canvas,
    ctx: canvas.getContext("2d", { alpha: false, desynchronized: true })!,
    sync,
    requestKeyframe: () => mediaPort?.postMessage({ t: "keyframe", stream } satisfies PortFromView),
    unsupported: (codec, rivVideo) => postMain({ t: "undecodable", id: viewId, codec, rivVideo }),
    recovered: () => postMain({ t: "recovered", id: viewId }),
    presented: () => { if (stream === 0) output?.update(); },
    resized: (w, h) => postMain({ t: "size", id: viewId, stream, w, h, firstSeq }),
  });
  screens.set(stream, { video, seen: false, firstSeq });
}

function resetAll() {
  output?.close();
  output = null;
  for (const s of screens.values()) {
    s.video.reset();
    s.seen = false;
  }
  audio.reset();
  sync.reset();
}

function onPacket(buf: ArrayBuffer) {
  if (buf.byteLength < 4) return;
  const pkt = new Uint8Array(buf, 4);
  const dv = new DataView(buf, 4);
  switch (media.kind(dv)) {
    case media.VIDEO: {
      const stream = media.videoStream(dv);
      const h = media.videoHeader(dv);
      const screen = screens.get(stream);
      if (h && screen) {
        // 换应用时旧窗口的帧可能仍在路上。按 32 位循环序号比较，和共享解码路径一致。
        if (screen.firstSeq !== undefined && ((h.seq - screen.firstSeq) | 0) < 0) break;
        screen.seen = true;
        screen.video.push(h, media.payload(pkt, dv));
      }
      break;
    }
    case media.AUDIO: {
      const a = media.audioHeader(dv);
      audio.push(a.start, a.captureUs, media.payload(pkt, dv));
      break;
    }
  }
}

self.onmessage = (e: MessageEvent<ToViewWorker>) => {
  const m = e.data;
  switch (m.t) {
    case "init":
      viewId = m.id;
      mediaPort = m.port;
      mediaPort.onmessage = (ev: MessageEvent<PortToView>) => {
        if (ev.data.t === "pkt") onPacket(ev.data.buf);
        else if (ev.data.t === "reset") resetAll();
        else if (ev.data.t === "riv") {
          installRiv(ev.data.backend);
          void supportedWebDecoders().then((codecs) => {
            if (!codecs.includes("riv")) codecs.push("riv");
            if (mediaPort) postMain({ t: "rivDecoders", id: viewId, codecs });
          });
        }
        else {
          const { generation, url } = ev.data;
          output?.close();
          output = generation && url ? new ScreenOutput(url, () => screens.get(0)?.video.latest ?? null,
            (state) => postMain({ t: "screenOutput", id: viewId, generation, state })) : null;
        }
      };
      addCanvas(0, m.canvas);
      return;
    case "canvas":
      addCanvas(m.stream, m.canvas, m.firstSeq);
      if (m.firstSeq !== undefined) mediaPort?.postMessage({ t: "keyframe", stream: m.stream } satisfies PortFromView);
      return;
    case "sync":
      sync.enabled = m.on;
      if (!m.on) for (const s of screens.values()) s.video.flush();
      updateSync();
      return;
    case "audio":
      audio.setPort(m.port);
      return;
    case "mic":
      mic.setPort(m.port);
      return;
    case "clock":
      sync.onAudioClock(m.hostUs, m.at - performance.timeOrigin, m.appliedMs);
      updateSync();
      return;
    case "keyframe":
      for (const [stream, s] of screens) {
        if (stream === 0 || s.seen) mediaPort?.postMessage({ t: "keyframe", stream } satisfies PortFromView);
      }
      return;
    case "layout":
      screens.get(m.stream)?.video.setLayout(m.area, m.enhance);
      return;
    case "dispose":
      output?.close();
      output = null;
      for (const s of screens.values()) s.video.dispose();
      screens.clear();
      audio.setPort(null);
      mic.setPort(null);
      mediaPort?.close();
      mediaPort = null;
      return;
  }
};

setInterval(() => {
  if (!viewId || !mediaPort) return;
  let maxDecode = 0;
  for (const s of screens.values()) maxDecode = Math.max(maxDecode, s.video.decodeAvg);
  postMain({ t: "stats", id: viewId, decodeMs: maxDecode, sync: sync.stats() });
}, STATS_MS);
