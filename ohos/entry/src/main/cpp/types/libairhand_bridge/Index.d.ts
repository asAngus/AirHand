export const init: (filter?: string) => number;
export const checkFingerprint: (fp: string) => string | null;
export const ctlStart: (cfgJson: string) => number;
export const ctlStop: (handle: number) => void;
export const ctlCall: (handle: number, cmdJson: string) => string;
export const ctlCallAsync: (handle: number, cmdJson: string) => Promise<string>;
export const ctlStartEventLoop: (handle: number, onEvent: (json: string) => void) => void;
export const ctlStartSessionLoop: (
  handle: number,
  sid: number,
  audioEnabled: boolean,
  onSessionEvent: (json: string) => void,
  onCursor: (metaJson: string, rgba: ArrayBuffer | null) => void,
) => void;
export const ctlStopSessionLoop: (handle: number, sid: number) => void;
export const ctlAttachSurface: (handle: number, sid: number, surfaceId: string) => void;
export const ctlDetachSurface: (handle: number, sid: number) => void;
export const ctlSetAudioEnabled: (handle: number, sid: number, enabled: boolean) => void;
export const filesListAsync: (key: number, pathJson: string, recursive: boolean) => Promise<string>;
export const filesDownloadAsync: (
  key: number,
  pathJson: string,
  size: number,
  mtime: number,
  destPath: string,
) => Promise<string>;
export const filesReady: (key: number) => void;
export const ctlOfferLocalFile: (handle: number, sid: number, fileName: string, localPath: string) => string;
