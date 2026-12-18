import { fileIo as fs } from '@kit.CoreFileKit';
import { closeDrop, DROP_TYPES, openDrop } from '../utils/FileDrop';
import { common } from '@kit.AbilityKit';
import { pasteboard } from '@kit.BasicServicesKit';
import { inputMethod } from '@kit.IMEKit';
import { hilog } from '@kit.PerformanceAnalysisKit';
import { KeyboardAvoidMode, promptAction, router, window } from '@kit.ArkUI';
import { ActiveSessionSnapshot, AirhandController } from '../model/AirhandController';
import {
  CodecId,
  DisplayInfo,
  formatProblem,
  MouseMode,
  PresetId,
  QUALITY_PRESETS,
} from '../model/Types';
import { InputBuilder, mapOhosKeyCodeToW3c, RemoteInputEvent } from '../utils/InputProtocol';
import { PinyinCandidate, PinyinComposition } from '../utils/Pinyin';

interface VideoFrameRect {
  left: number;
  top: number;
  w: number;
  h: number;
}

interface NormalizedPoint {
  x: number;
  y: number;
}

type PadInputMode = 'abc' | 'ABC' | '123' | '拼音';
type PadLayout = 't9' | 'qwerty';
type VideoScaleMode = 'fill' | 'fit' | 'cover';

interface TouchPt {
  id: number;
  x: number;
  y: number;
}

interface T9KeySpec {
  id: string;
  digit: string;
  sub: string;
  lower: string[];
  upper: string[];
}

const T9_KEY_ROWS: T9KeySpec[][] = [
  [
    { id: '1', digit: '1', sub: '.,?', lower: ['.', ',', '?', '!', ':', '-', '/', '1'], upper: ['.', ',', '?', '!', ':', '-', '/', '1'] },
    { id: '2', digit: '2', sub: 'ABC', lower: ['a', 'b', 'c', '2'], upper: ['A', 'B', 'C', '2'] },
    { id: '3', digit: '3', sub: 'DEF', lower: ['d', 'e', 'f', '3'], upper: ['D', 'E', 'F', '3'] },
  ],
  [
    { id: '4', digit: '4', sub: 'GHI', lower: ['g', 'h', 'i', '4'], upper: ['G', 'H', 'I', '4'] },
    { id: '5', digit: '5', sub: 'JKL', lower: ['j', 'k', 'l', '5'], upper: ['J', 'K', 'L', '5'] },
    { id: '6', digit: '6', sub: 'MNO', lower: ['m', 'n', 'o', '6'], upper: ['M', 'N', 'O', '6'] },
  ],
  [
    { id: '7', digit: '7', sub: 'PQRS', lower: ['p', 'q', 'r', 's', '7'], upper: ['P', 'Q', 'R', 'S', '7'] },
    { id: '8', digit: '8', sub: 'TUV', lower: ['t', 'u', 'v', '8'], upper: ['T', 'U', 'V', '8'] },
    { id: '9', digit: '9', sub: 'WXYZ', lower: ['w', 'x', 'y', 'z', '9'], upper: ['W', 'X', 'Y', 'Z', '9'] },
  ],
  [
    { id: '*', digit: '*', sub: '符号', lower: ['@', '_', '+', '=', '(', ')', '*', '#'], upper: ['@', '_', '+', '=', '(', ')', '*', '#'] },
    { id: '0', digit: '0', sub: '0/+', lower: ['0', '+', '~', '`', '\\'], upper: ['0', '+', '~', '`', '\\'] },
    { id: '#', digit: '#', sub: '#/%', lower: ['#', '$', '%', '&', ';', '"', "'"], upper: ['#', '$', '%', '&', ';', '"', "'"] },
  ],
];

const QWERTY_ROW1_LOWER: string[] = ['q', 'w', 'e', 'r', 't', 'y', 'u', 'i', 'o', 'p'];
const QWERTY_ROW1_UPPER: string[] = ['Q', 'W', 'E', 'R', 'T', 'Y', 'U', 'I', 'O', 'P'];
const QWERTY_ROW1_NUM: string[] = ['1', '2', '3', '4', '5', '6', '7', '8', '9', '0'];
const QWERTY_ROW2_LOWER: string[] = ['a', 's', 'd', 'f', 'g', 'h', 'j', 'k', 'l'];
const QWERTY_ROW2_UPPER: string[] = ['A', 'S', 'D', 'F', 'G', 'H', 'J', 'K', 'L'];
const QWERTY_ROW2_NUM: string[] = ['@', '#', '$', '%', '&', '*', '-', '+', '='];
const QWERTY_ROW3_LOWER: string[] = ['z', 'x', 'c', 'v', 'b', 'n', 'm'];
const QWERTY_ROW3_UPPER: string[] = ['Z', 'X', 'C', 'V', 'B', 'N', 'M'];
const QWERTY_ROW3_NUM: string[] = [',', '.', '?', '!', '/', ':', ';'];

@Entry
@Component
struct RemoteDesktopPage {
  private ctl: AirhandController = AirhandController.get();
  private xController: XComponentController = new XComponentController();
  private unsub: (() => void) | null = null;

  @State session: ActiveSessionSnapshot | null = null;
  @State viewWidth: number = 1;
  @State viewHeight: number = 1;
  @State winWidthVp: number = 0;
  @State winHeightVp: number = 0;
  @State rootOffsetX: number = 0;
  @State rootOffsetY: number = 0;
  @State scaleMode: VideoScaleMode = 'fill';
  @State viewZoom: number = 1.0;
  @State viewPanX: number = 0;
  @State viewPanY: number = 0;

  @State dropHover: boolean = false;
  @State dropBusy: boolean = false;
  private dropGeneration: number = 0;
  private surfaceLoaded: boolean = false;
  private lastSurfW: number = 0;
  private lastSurfH: number = 0;
  private winSizeListener: ((sz: window.Size) => void) | null = null;

  @State toolbarOpen: boolean = false;
  @State imeActive: boolean = false;
  @State keyboardHeightVp: number = 0;

  // 可拖动悬浮菜单坐标（避开顶部 26vp 系统下拉热区，支持收起与任意拖动）
  @State ctrlX: number = 16;
  @State ctrlY: number = 38;
  private ctrlDragStartX: number = 16;
  private ctrlDragStartY: number = 38;

  // 键盘弹出时辅助条的拖动偏移
  @State imeBarDx: number = 0;
  @State imeBarDy: number = 0;
  private imeBarStartDx: number = 0;
  private imeBarStartDy: number = 0;

  // 默认 4 方形悬浮 9 宫格键盘状态（可拖动、可切 26 键 / 系统输入法）
  @State padOpen: boolean = false;
  @State padLayout: PadLayout = 't9';
  @State padMode: PadInputMode = 'abc';
  @State pinyin: PinyinComposition = new PinyinComposition();
  @State candidatePage: number = 0;
  private returnToChinese: boolean = false;
  @State padX: number = -1;
  @State padY: number = -1;
  private padDragStartX: number = 0;
  private padDragStartY: number = 0;
  @State pendingKeyId: string = '';
  @State pendingChoices: string[] = [];
  @State pendingIndex: number = 0;
  private pendingTimer: number = -1;
  private hardwareKeys: string[] = [];

  private imeController: inputMethod.InputMethodController = inputMethod.getController();
  private imeAttached: boolean = false;
  private imeListenersBound: boolean = false;
  private mainWin: window.Window | null = null;
  private kbListener: ((h: number) => void) | null = null;

  // 本地指针渲染位置（即时跟随手指，避免等待会话刷新）
  @State localCursorX: number = 0.5;
  @State localCursorY: number = 0.5;

  // 高精度触控状态机（对齐 Android Gestures.kt：死区防抖、加速度、双击拖拽、长按右键、安全多指）
  private touchMap: Map<number, TouchPt> = new Map();
  private gKind: 'none' | 'one' | 'two' | 'done' = 'none';
  private gMaxFingers: number = 0;
  private gStartX: number = 0;
  private gStartY: number = 0;
  private gStartT: number = 0;
  private gLastX: number = 0;
  private gLastY: number = 0;
  private gLastT: number = 0;
  private gMoved: boolean = false;
  private gLongFired: boolean = false;
  private gDragging: boolean = false;
  private gDoubleTapDrag: boolean = false;
  private gLongTimer: number = -1;
  private gLastTapT: number = -10000;
  private gLastTapX: number = 0;
  private gLastTapY: number = 0;
  private gTwoStartT: number = 0;
  private gTwoStartCx: number = 0;
  private gTwoStartCy: number = 0;
  private gTwoStartSpan: number = 0;
  private gTwoLastCx: number = 0;
  private gTwoLastCy: number = 0;
  private gTwoLastSpan: number = 0;
  private gTwoKind: number = 0;
  private gTwoMoved: boolean = false;
  private wheelAccX: number = 0;
  private wheelAccY: number = 0;

  aboutToAppear(): void {
    this.session = this.ctl.getSession();
    this.unsub = this.ctl.subscribe(() => {
      const next = this.ctl.getSession();
      if (next?.phase !== 'live' || next.viewOnly || next.sid !== this.session?.sid || next.handle !== this.session?.handle) {
        this.cancelPadInput();
        this.hardwareKeys = [];
      }
      if (!next || next.phase !== 'live' || next.viewOnly || next.mouseLocked) this.cancelDrop();
      this.session = next;
      this.syncSurfaceRect();
    });
    try {
      this.getUIContext().setKeyboardAvoidMode(KeyboardAvoidMode.NONE);
    } catch (e) {
    }
    this.setupWindowLandscape();
  }

  onPageShow(): void {
    this.applyLandscapeOrientation();
  }

  onPageHide(): void {
    this.releaseHardwareKeys();
    this.cancelDrop();
    this.cancelPadInput();
  }

  aboutToDisappear(): void {
    this.releaseHardwareKeys();
    this.cancelDrop();
    this.cancelPadInput();
    this.cancelLongTimer();
    if (this.gDragging) {
      this.gDragging = false;
      this.ctl.sendInput([InputBuilder.mouseButton('left', false)]);
    }
    this.closeIme();
    this.unbindImeListeners();
    try {
      this.getUIContext().setKeyboardAvoidMode(KeyboardAvoidMode.OFFSET);
    } catch (e) {
    }
    this.restoreWindowPortrait();
    if (this.unsub) {
      this.unsub();
      this.unsub = null;
    }
    this.ctl.detachSurface();
  }

  private getAbilityContext(): common.UIAbilityContext | null {
    return this.ctl.getContext();
  }

  private setupWindowLandscape(): void {
    const ctx = this.getAbilityContext();
    if (!ctx) return;
    window.getLastWindow(ctx).then((win: window.Window) => {
      this.mainWin = win;
      this.applyLandscapeOnWindow(win);
      this.refreshWindowSize(win);
      this.winSizeListener = (sz: window.Size) => {
        this.applyWindowPixelSize(sz.width, sz.height);
      };
      win.on('windowSizeChange', this.winSizeListener);
      this.kbListener = (heightPx: number) => {
        try {
          this.keyboardHeightVp = heightPx > 0 ? this.getUIContext().px2vp(heightPx) : 0;
        } catch (e) {
          this.keyboardHeightVp = heightPx > 0 ? heightPx / 3 : 0;
        }
        if (heightPx === 0 && this.imeActive) {
          this.closeIme();
        }
      };
      win.on('keyboardHeightChange', this.kbListener);
    }).catch((err: Error) => {
      hilog.warn(0x0420, 'RemoteDesktop', 'getLastWindow failed: %{public}s', JSON.stringify(err));
    });
  }

  private refreshWindowSize(win: window.Window): void {
    try {
      const rect = win.getWindowProperties().windowRect;
      this.applyWindowPixelSize(rect.width, rect.height);
    } catch (e) {
    }
  }

  private applyWindowPixelSize(wPx: number, hPx: number): void {
    if (wPx <= 0 || hPx <= 0) return;
    try {
      this.winWidthVp = this.getUIContext().px2vp(wPx);
      this.winHeightVp = this.getUIContext().px2vp(hPx);
    } catch (e) {
      this.winWidthVp = wPx / 3;
      this.winHeightVp = hPx / 3;
    }
    this.syncSurfaceRect();
  }

  private applyLandscapeOrientation(): void {
    if (this.mainWin) {
      this.applyLandscapeOnWindow(this.mainWin);
      this.refreshWindowSize(this.mainWin);
    }
  }

  private applyLandscapeOnWindow(win: window.Window): void {
    win.setPreferredOrientation(window.Orientation.AUTO_ROTATION_LANDSCAPE).catch(() => {});
    win.setWindowLayoutFullScreen(true).catch(() => {});
    try {
      win.setImmersiveModeEnabledState(true);
    } catch (e) {
    }
    win.setWindowSystemBarEnable([]).catch(() => {});
    win.setSpecificSystemBarEnabled('status', false, false).catch(() => {});
    win.setSpecificSystemBarEnabled('navigation', false, false).catch(() => {});
    win.setSpecificSystemBarEnabled('navigationIndicator', false, false).catch(() => {});
    win.setGestureBackEnabled(false).catch(() => {});
    win.setWindowKeepScreenOn(true).catch(() => {});
  }

  private restoreWindowPortrait(): void {
    const win = this.mainWin;
    if (!win) return;
    if (this.winSizeListener) {
      try {
        win.off('windowSizeChange', this.winSizeListener);
      } catch (e) {
      }
      this.winSizeListener = null;
    }
    if (this.kbListener) {
      try {
        win.off('keyboardHeightChange', this.kbListener);
      } catch (e) {
      }
      this.kbListener = null;
    }
    win.setWindowKeepScreenOn(false).catch(() => {});
    win.setGestureBackEnabled(true).catch(() => {});
    try {
      win.setImmersiveModeEnabledState(false);
    } catch (e) {
    }
    win.setSpecificSystemBarEnabled('status', true, false).catch(() => {});
    win.setSpecificSystemBarEnabled('navigation', true, false).catch(() => {});
    win.setSpecificSystemBarEnabled('navigationIndicator', true, false).catch(() => {});
    win.setWindowSystemBarEnable(['status', 'navigation']).catch(() => {});
    win.setWindowLayoutFullScreen(false).catch(() => {});
    win.setPreferredOrientation(window.Orientation.PORTRAIT).catch(() => {});
    this.mainWin = null;
  }

  private bindImeListeners(): void {
    if (this.imeListenersBound) return;
    this.imeListenersBound = true;
    this.imeController.on('insertText', (text: string) => {
      if (text && text.length > 0) {
        this.ctl.sendInput([InputBuilder.text(text)]);
      }
    });
    this.imeController.on('deleteLeft', (length: number) => {
      const n = Math.max(1, Math.min(length, 32));
      const events: RemoteInputEvent[] = [];
      for (let i = 0; i < n; i++) {
        events.push(InputBuilder.key('Backspace', true));
        events.push(InputBuilder.key('Backspace', false));
      }
      this.ctl.sendInput(events);
    });
    this.imeController.on('deleteRight', (length: number) => {
      const n = Math.max(1, Math.min(length, 32));
      const events: RemoteInputEvent[] = [];
      for (let i = 0; i < n; i++) {
        events.push(InputBuilder.key('Delete', true));
        events.push(InputBuilder.key('Delete', false));
      }
      this.ctl.sendInput(events);
    });
    this.imeController.on('sendFunctionKey', (_fk: inputMethod.FunctionKey) => {
      this.ctl.sendInput(InputBuilder.chord(['Enter']));
    });
    this.imeController.on('moveCursor', (direction: inputMethod.Direction) => {
      let code: string | null = null;
      if (direction === inputMethod.Direction.CURSOR_UP) code = 'ArrowUp';
      else if (direction === inputMethod.Direction.CURSOR_DOWN) code = 'ArrowDown';
      else if (direction === inputMethod.Direction.CURSOR_LEFT) code = 'ArrowLeft';
      else if (direction === inputMethod.Direction.CURSOR_RIGHT) code = 'ArrowRight';
      if (code) {
        this.ctl.sendInput(InputBuilder.chord([code]));
      }
    });
    this.imeController.on('sendKeyboardStatus', (status: inputMethod.KeyboardStatus) => {
      if (status === inputMethod.KeyboardStatus.HIDE) {
        this.imeActive = false;
      } else if (status === inputMethod.KeyboardStatus.SHOW) {
        this.imeActive = true;
      }
    });
  }

  private unbindImeListeners(): void {
    if (!this.imeListenersBound) return;
    this.imeListenersBound = false;
    try {
      this.imeController.off('insertText');
      this.imeController.off('deleteLeft');
      this.imeController.off('deleteRight');
      this.imeController.off('sendFunctionKey');
      this.imeController.off('moveCursor');
      this.imeController.off('sendKeyboardStatus');
    } catch (e) {
    }
  }

  private toggleIme(): void {
    if (this.imeActive) {
      this.closeIme();
    } else if (this.padOpen) {
      this.closeFloatingPad();
    } else {
      this.openFloatingPad();
    }
  }

  private getPadWidth(): number {
    if (this.padLayout === 'qwerty') {
      return Math.min(430, Math.max(336, this.getFullViewWidth() - 24));
    }
    return 242;
  }

  private getPadHeight(): number {
    if (this.padLayout === 'qwerty') return this.padMode === '拼音' ? 258 : 222;
    return this.padMode === '拼音' ? 274 : 242;
  }

  private openFloatingPad(): void {
    if (this.imeActive || this.imeAttached) {
      this.closeIme();
    }
    this.toolbarOpen = false;
    const pw = this.getPadWidth();
    const ph = this.getPadHeight();
    if (this.padX < 0 || this.padY < 0) {
      this.clampPadPos(this.getFullViewWidth() - pw - 14, this.getFullViewHeight() - ph - 14);
    } else {
      this.clampPadPos(this.padX, this.padY);
    }
    this.padOpen = true;
  }

  private closeFloatingPad(): void {
    this.commitPendingChar();
    this.clearPinyin();
    this.padOpen = false;
  }

  private togglePadLayout(): void {
    this.commitPendingChar();
    this.clearPinyin();
    const oldW = this.getPadWidth();
    this.padLayout = this.padLayout === 't9' ? 'qwerty' : 't9';
    const newW = this.getPadWidth();
    const curX = this.padX >= 0 ? this.padX : Math.max(6, this.getFullViewWidth() - oldW - 14);
    const curY = this.padY >= 0 ? this.padY : Math.max(6, this.getFullViewHeight() - this.getPadHeight() - 14);
    // 切换成更宽的 26 键时保持右对齐或居中不溢出屏幕
    const adjustedX = curX + (oldW - newW) / 2;
    this.clampPadPos(adjustedX, curY);
  }

  private clampPadPos(x: number, y: number): void {
    const pw = this.getPadWidth();
    const ph = this.getPadHeight();
    const maxX = Math.max(6, this.getFullViewWidth() - pw - 6);
    const maxY = Math.max(24, this.getFullViewHeight() - ph - 6);
    this.padX = Math.max(6, Math.min(maxX, x));
    this.padY = Math.max(24, Math.min(maxY, y));
  }

  private cancelPadInput(): void {
    if (this.pendingKeyId) this.clearPendingKey(false);
    this.clearPinyin();
  }

  private clearPinyin(): void {
    if (this.pinyin.keys) this.updatePinyin('');
  }

  private updatePinyin(keys: string): void {
    this.candidatePage = 0;
    this.pinyin = new PinyinComposition(keys);
  }

  private pickPinyin(candidate: PinyinCandidate): void {
    // 异步断线或换页时，旧候选的点击事件可能在清空之后才到。
    if (!this.pinyin.pages[this.candidatePage]?.includes(candidate)) return;
    // 每个字母对应九宫格的一次按键。选了前半段时，剩余拼音仍留在本机。
    this.updatePinyin(this.pinyin.keys.slice(candidate.spelling.length));
    this.ctl.sendInput([InputBuilder.text(candidate.text)]);
  }

  private confirmPinyin(): boolean {
    if (!this.pinyin.keys) return false;
    const page = this.pinyin.pages[this.candidatePage];
    if (page && page.length > 0) this.pickPinyin(page[0]);
    // 不完整的拼音也要拦住空格和回车，不能在远端误执行命令。
    return true;
  }

  private setPadMode(mode: PadInputMode): void {
    this.commitPendingChar();
    this.clearPinyin();
    this.padMode = mode;
    if (this.padOpen) this.clampPadPos(this.padX, this.padY);
  }

  private toggleChinese(): void {
    this.setPadMode(this.padMode === '拼音' ? 'abc' : '拼音');
  }

  private toggleNumbers(): void {
    if (this.padMode === '123') {
      this.setPadMode(this.returnToChinese ? '拼音' : 'abc');
    } else {
      this.returnToChinese = this.padMode === '拼音';
      this.setPadMode('123');
    }
  }

  private sendPadDirectChar(ch: string): void {
    if (!ch || ch.length === 0) return;
    if (this.padMode === '拼音') {
      if ((ch >= 'a' && ch <= 'z') || (ch >= '2' && ch <= '9')) {
        if (this.pinyin.keys.length < 32) this.updatePinyin(this.pinyin.keys + ch);
        return;
      }
      // 标点可以连同完整首选词一起提交，未拼完时不丢字、不提前发送。
      if (this.pinyin.keys) {
        const first = this.pinyin.pages[this.candidatePage]?.[0];
        if (!first || first.spelling.length !== this.pinyin.keys.length) return;
        this.clearPinyin();
        this.ctl.sendInput([InputBuilder.text(first.text + ch)]);
        return;
      }
    }
    this.commitPendingChar();
    this.ctl.sendInput([InputBuilder.text(ch)]);
  }

  private toggleQwertyShiftOrMode(): void {
    if (this.padMode === '拼音') {
      this.sendPadDirectChar('？');
    } else if (this.padMode === '123') {
      this.toggleNumbers();
    } else if (this.padMode === 'abc') {
      this.padMode = 'ABC';
    } else {
      this.padMode = 'abc';
    }
  }

  private clearPendingTimer(): void {
    if (this.pendingTimer >= 0) {
      clearTimeout(this.pendingTimer);
      this.pendingTimer = -1;
    }
  }

  private clearPendingKey(commit: boolean): void {
    this.clearPendingTimer();
    if (commit && this.pendingChoices.length > 0) {
      const ch = this.pendingChoices[this.pendingIndex] ?? '';
      if (ch.length > 0) {
        this.ctl.sendInput([InputBuilder.text(ch)]);
      }
    }
    this.pendingKeyId = '';
    this.pendingChoices = [];
    this.pendingIndex = 0;
  }

  private commitPendingChar(): void {
    this.clearPendingKey(true);
  }

  private schedulePendingCommit(): void {
    this.clearPendingTimer();
    this.pendingTimer = setTimeout(() => {
      this.pendingTimer = -1;
      this.commitPendingChar();
    }, 750);
  }

  private onT9KeyPress(spec: T9KeySpec): void {
    if (this.padMode === '拼音') {
      if (spec.id === '0') {
        this.handlePadSpace();
      } else {
        this.sendPadDirectChar(this.chineseT9Key(spec.id));
      }
      return;
    }
    if (this.padMode === '123') {
      this.commitPendingChar();
      this.ctl.sendInput([InputBuilder.text(spec.digit)]);
      return;
    }
    const choices = this.padMode === 'ABC' ? spec.upper : spec.lower;
    if (this.pendingKeyId === spec.id && this.pendingChoices.length > 0) {
      this.pendingIndex = (this.pendingIndex + 1) % this.pendingChoices.length;
      this.schedulePendingCommit();
      return;
    }
    this.commitPendingChar();
    this.pendingKeyId = spec.id;
    this.pendingChoices = choices;
    this.pendingIndex = 0;
    this.schedulePendingCommit();
  }

  private chineseT9Key(key: string): string {
    if (key === '1') return '，';
    if (key === '*') return '。';
    if (key === '#') return '？';
    if (key === '0') return '空格';
    return key;
  }

  private pickPendingChoice(idx: number): void {
    this.clearPendingTimer();
    const ch = this.pendingChoices[idx] ?? '';
    this.pendingKeyId = '';
    this.pendingChoices = [];
    this.pendingIndex = 0;
    if (ch.length > 0) {
      this.ctl.sendInput([InputBuilder.text(ch)]);
    }
  }

  private handlePadBackspace(): void {
    if (this.pinyin.keys) {
      this.updatePinyin(this.pinyin.keys.slice(0, -1));
      return;
    }
    if (this.pendingKeyId !== '') {
      this.clearPendingKey(false);
      return;
    }
    this.ctl.sendInput(InputBuilder.chord(['Backspace']));
  }

  private handlePadSpace(): void {
    if (this.confirmPinyin()) return;
    this.commitPendingChar();
    this.ctl.sendInput([InputBuilder.text(' ')]);
  }

  private handlePadEnter(): void {
    if (this.confirmPinyin()) return;
    this.commitPendingChar();
    this.ctl.sendInput(InputBuilder.chord(['Enter']));
  }

  private cyclePadMode(): void {
    if (this.padMode === 'abc') {
      this.setPadMode('ABC');
    } else {
      this.toggleNumbers();
    }
  }

  private switchToSystemIme(): void {
    this.closeFloatingPad();
    this.openIme();
  }

  private openIme(): void {
    const winId = this.mainWin ? this.mainWin.getWindowProperties().id : undefined;
    const cfg: inputMethod.TextConfig = {
      inputAttribute: {
        textInputType: inputMethod.TextInputType.TEXT,
        enterKeyType: inputMethod.EnterKeyType.UNSPECIFIED,
      },
      windowId: winId,
    };
    this.imeController.attach(true, cfg).then(() => {
      this.imeAttached = true;
      this.imeActive = true;
      this.imeBarDx = 0;
      this.imeBarDy = 0;
      this.bindImeListeners();
      hilog.info(0x0420, 'RemoteDesktop', 'IME attached and keyboard shown');
    }).catch((err: Error) => {
      hilog.error(0x0420, 'RemoteDesktop', 'attach IME failed: %{public}s', JSON.stringify(err));
      promptAction.showToast({ message: '拉起系统输入法失败' });
    });
  }

  private closeIme(): void {
    this.imeActive = false;
    if (!this.imeAttached) return;
    this.imeAttached = false;
    this.unbindImeListeners();
    this.imeController.stopInputSession().catch(() => {});
    this.imeController.detach().catch(() => {});
  }

  private clampCtrlPos(x: number, y: number): void {
    const maxX = Math.max(20, this.getFullViewWidth() - (this.toolbarOpen ? 320 : 120));
    const maxY = Math.max(26, this.getFullViewHeight() - (this.toolbarOpen ? 120 : 42));
    this.ctrlX = Math.max(12, Math.min(maxX, x));
    this.ctrlY = Math.max(26, Math.min(maxY, y));
  }

  private getFullViewWidth(): number {
    return Math.max(1, this.winWidthVp > 1 ? this.winWidthVp : this.viewWidth);
  }

  private getFullViewHeight(): number {
    return Math.max(1, this.winHeightVp > 1 ? this.winHeightVp : this.viewHeight);
  }

  private computeBaseVideoRect(): VideoFrameRect {
    const vw = this.getFullViewWidth();
    const vh = this.getFullViewHeight();
    const rw = this.session?.videoWidth ?? 0;
    const rh = this.session?.videoHeight ?? 0;
    if (rw <= 0 || rh <= 0 || this.scaleMode === 'fill') {
      return { left: 0, top: 0, w: vw, h: vh };
    }
    const videoRatio = rw / rh;
    const viewRatio = vw / vh;
    if (this.scaleMode === 'cover') {
      if (videoRatio > viewRatio) {
        const w = vh * videoRatio;
        return { left: (vw - w) / 2, top: 0, w, h: vh };
      } else {
        const h = vw / videoRatio;
        return { left: 0, top: (vh - h) / 2, w: vw, h };
      }
    }
    if (videoRatio > viewRatio) {
      const h = vw / videoRatio;
      return { left: 0, top: (vh - h) / 2, w: vw, h };
    } else {
      const w = vh * videoRatio;
      return { left: (vw - w) / 2, top: 0, w, h: vh };
    }
  }

  private computeVideoFrameRect(): VideoFrameRect {
    const base = this.computeBaseVideoRect();
    if (this.viewZoom <= 1.001) {
      return base;
    }
    return {
      left: base.left + this.viewPanX,
      top: base.top + this.viewPanY,
      w: base.w * this.viewZoom,
      h: base.h * this.viewZoom,
    };
  }

  private clampViewPan(panX: number, panY: number, zoom: number): void {
    if (zoom <= 1.01) {
      this.viewZoom = 1.0;
      this.viewPanX = 0;
      this.viewPanY = 0;
      return;
    }
    const vw = this.getFullViewWidth();
    const vh = this.getFullViewHeight();
    const base = this.computeBaseVideoRect();
    const scaledW = base.w * zoom;
    const scaledH = base.h * zoom;

    let absLeft = base.left + panX;
    if (scaledW >= vw) {
      absLeft = Math.max(vw - scaledW, Math.min(0, absLeft));
    } else {
      absLeft = (vw - scaledW) / 2;
    }

    let absTop = base.top + panY;
    if (scaledH >= vh) {
      absTop = Math.max(vh - scaledH, Math.min(0, absTop));
    } else {
      absTop = (vh - scaledH) / 2;
    }

    this.viewZoom = zoom;
    this.viewPanX = absLeft - base.left;
    this.viewPanY = absTop - base.top;
  }

  private zoomAround(factor: number, fxLocal: number, fyLocal: number, panDx: number, panDy: number): void {
    const oldZoom = this.viewZoom;
    const newZoom = Math.max(1.0, Math.min(4.0, oldZoom * factor));
    if (newZoom <= 1.02 && factor < 1.0) {
      this.resetZoom();
      return;
    }
    const base = this.computeBaseVideoRect();
    const oldLeft = base.left + this.viewPanX;
    const oldTop = base.top + this.viewPanY;
    const oldW = Math.max(1, base.w * oldZoom);
    const oldH = Math.max(1, base.h * oldZoom);

    const fx = fxLocal + this.rootOffsetX;
    const fy = fyLocal + this.rootOffsetY;
    const u = (fx - oldLeft) / oldW;
    const v = (fy - oldTop) / oldH;

    const newW = base.w * newZoom;
    const newH = base.h * newZoom;
    const nextPanX = (fx - u * newW) - base.left + panDx;
    const nextPanY = (fy - v * newH) - base.top + panDy;
    this.clampViewPan(nextPanX, nextPanY, newZoom);
  }

  private resetZoom(): void {
    this.viewZoom = 1.0;
    this.viewPanX = 0;
    this.viewPanY = 0;
  }

  private followZoomCursor(): void {
    if (this.viewZoom <= 1.01) return;
    const vw = this.getFullViewWidth();
    const vh = this.getFullViewHeight();
    const r = this.computeVideoFrameRect();
    const cx = r.left + this.localCursorX * r.w;
    const cy = r.top + this.localCursorY * r.h;
    const mx = vw * 0.14;
    const my = Math.min(vh * 0.18, 48);
    let dx = 0;
    let dy = 0;
    if (r.w > vw) {
      if (cx < mx) dx = mx - cx;
      else if (cx > vw - mx) dx = (vw - mx) - cx;
    }
    if (r.h > vh) {
      if (cy < my) dy = my - cy;
      else if (cy > vh - my) dy = (vh - my) - cy;
    }
    if (dx !== 0 || dy !== 0) {
      this.clampViewPan(this.viewPanX + dx, this.viewPanY + dy, this.viewZoom);
    }
  }

  private syncSurfaceRect(): void {
    if (!this.surfaceLoaded) return;
    const r = this.computeBaseVideoRect();
    let pxW = Math.round(r.w * 3);
    let pxH = Math.round(r.h * 3);
    try {
      pxW = Math.round(this.getUIContext().vp2px(r.w));
      pxH = Math.round(this.getUIContext().vp2px(r.h));
    } catch (e) {
    }
    pxW = Math.max(1, Math.min(8192, pxW));
    pxH = Math.max(1, Math.min(8192, pxH));
    if (pxW === this.lastSurfW && pxH === this.lastSurfH) return;
    this.lastSurfW = pxW;
    this.lastSurfH = pxH;
    try {
      this.xController.setXComponentSurfaceRect({
        offsetX: 0,
        offsetY: 0,
        surfaceWidth: pxW,
        surfaceHeight: pxH,
      });
      hilog.info(0x0420, 'RemoteDesktop',
        'SurfaceRect %{public}s surf=%{public}dx%{public}d winVp=%{public}dx%{public}d viewVp=%{public}dx%{public}d offset=%{public}d,%{public}d video=%{public}dx%{public}d',
        this.scaleMode, pxW, pxH,
        Math.round(this.winWidthVp), Math.round(this.winHeightVp),
        Math.round(this.viewWidth), Math.round(this.viewHeight),
        Math.round(this.rootOffsetX), Math.round(this.rootOffsetY),
        this.session?.videoWidth ?? 0, this.session?.videoHeight ?? 0);
    } catch (e) {
    }
  }

  private cycleScaleMode(): void {
    this.resetZoom();
    if (this.scaleMode === 'fill') {
      this.scaleMode = 'fit';
      promptAction.showToast({ message: '画面: 等比完整（保留原比例）' });
    } else if (this.scaleMode === 'fit') {
      this.scaleMode = 'cover';
      promptAction.showToast({ message: '画面: 等比裁切铺满' });
    } else {
      this.scaleMode = 'fill';
      promptAction.showToast({ message: '画面: 铺满全屏（无黑边）' });
    }
    this.syncSurfaceRect();
  }

  private toNormalized(px: number, py: number): NormalizedPoint {
    const r = this.computeVideoFrameRect();
    const wx = px + this.rootOffsetX;
    const wy = py + this.rootOffsetY;
    return {
      x: Math.max(0, Math.min(1, (wx - r.left) / Math.max(1, r.w))),
      y: Math.max(0, Math.min(1, (wy - r.top) / Math.max(1, r.h))),
    };
  }

  private cancelDrop(): void {
    this.dropGeneration++;
    this.dropHover = false;
    this.dropBusy = false;
  }

  private canDropOn(sess: ActiveSessionSnapshot | null): boolean {
    return !!sess && sess.kind === 'desktop' && sess.phase === 'live' && sess.handle > 0 && sess.sid >= 0 &&
      !sess.viewOnly && !sess.mouseLocked && this.surfaceLoaded &&
      (sess.platform === 'windows' || sess.platform === 'mac' || sess.platform === 'linux');
  }

  private dropPoint(event: DragEvent): NormalizedPoint | null {
    if (this.dropBusy || !this.canDropOn(this.ctl.getSession())) return null;
    const x = event.getWindowX();
    const y = event.getWindowY();
    const r = this.computeVideoFrameRect();
    if (!(x >= r.left && x < r.left + r.w && y >= r.top && y < r.top + r.h)) return null;
    return this.toNormalized(x - this.rootOffsetX, y - this.rootOffsetY);
  }

  private dragOver(event: DragEvent): void {
    this.dropHover = this.dropPoint(event) !== null;
    event.dragBehavior = DragBehavior.COPY;
    event.setResult(this.dropHover ? DragResult.DROP_ENABLED : DragResult.DROP_DISABLED);
  }

  private dropNotice(message: string): void {
    try {
      this.getUIContext().getPromptAction().showToast({ message: message });
    } catch (_) {
      // 关闭会话时页面可能已销毁。
    }
  }

  private async dropOnDesktop(event: DragEvent): Promise<void> {
    this.dropHover = false;
    const sess = this.ctl.getSession();
    const point = this.dropPoint(event);
    if (!sess || !point) {
      event.setResult(DragResult.DRAG_FAILED);
      return;
    }
    const handles: fs.File[] = [];
    const id = ++this.dropGeneration;
    const handle = sess.handle;
    const sid = sess.sid;
    const display = sess.hello?.current;
    const platform = sess.platform;
    const stillHere = (): boolean => id === this.dropGeneration && this.ctl.getSession() === sess &&
      this.canDropOn(sess) && sess.handle === handle && sess.sid === sid && sess.platform === platform && sess.hello?.current === display;
    this.dropBusy = true;
    let accepted = false;
    try {
      const files = openDrop(event, handles);
      event.dragBehavior = DragBehavior.COPY;
      event.setResult(DragResult.DRAG_SUCCESSFUL);
      accepted = true;
      const ready = await this.ctl.dropFiles(handle, sid, files);
      if (!stillHere()) return;
      if (!ready) {
        this.dropNotice('远端未确认文件就绪，未自动粘贴');
        return;
      }
      this.syncCursor(point.x, point.y);
      this.ctl.sendInput([
        InputBuilder.mouseMove(point.x, point.y),
        InputBuilder.mouseButton('left', true),
        InputBuilder.mouseButton('left', false),
      ]);
      await new Promise<void>((resolve) => { setTimeout(resolve, 80); });
      if (!stillHere()) return;
      this.ctl.sendInput(InputBuilder.chord([sess.platform === 'mac' ? 'MetaLeft' : 'ControlLeft', 'KeyV']));
      this.dropNotice(`已请求远端粘贴 ${files.length} 个文件`);
    } catch (e) {
      if (!accepted) event.setResult(DragResult.DRAG_FAILED);
      if (stillHere()) {
        const reason = (e as Error).message || '无法读取文件';
        this.dropNotice(`拖放失败：${reason}`);
      }
    } finally {
      closeDrop(handles);
      if (id === this.dropGeneration) this.dropBusy = false;
    }
  }

  private cancelLongTimer(): void {
    if (this.gLongTimer >= 0) {
      clearTimeout(this.gLongTimer);
      this.gLongTimer = -1;
    }
  }

  private syncCursor(nx: number, ny: number): void {
    const cx = Math.max(0, Math.min(1, nx));
    const cy = Math.max(0, Math.min(1, ny));
    this.localCursorX = cx;
    this.localCursorY = cy;
    this.ctl.moveLocalCursor(cx, cy);
  }

  private accelGain(vpPerMs: number): number {
    if (vpPerMs < 0.15) return 0.65;
    if (vpPerMs < 0.6) return 0.65 + (vpPerMs - 0.15) * (0.7 / 0.45);
    return Math.min(2.2, 1.35 + (vpPerMs - 0.6) * 0.7);
  }

  private handleTouchEvent(event: TouchEvent): void {
    const sess = this.session;
    if (!sess || sess.phase !== 'live') return;
    const mode: MouseMode = sess.mouseMode;

    // 1. 多指直接触控透传（如果被控端支持）
    if (mode === 'touch' && sess.hello?.touch) {
      const events: RemoteInputEvent[] = [];
      for (let i = 0; i < event.changedTouches.length; i++) {
        const t = event.changedTouches[i];
        const norm = this.toNormalized(t.x, t.y);
        const phase = t.type === TouchType.Down
          ? 'down'
          : t.type === TouchType.Move
            ? 'move'
            : t.type === TouchType.Up
              ? 'up'
              : 'cancel';
        events.push(InputBuilder.touch(t.id % 10, phase, norm.x, norm.y));
      }
      this.ctl.sendInput(events);
      return;
    }

    const now = Date.now();
    const SLOP_VP = 6;
    const LONG_MS = 450;
    const DOUBLE_TAP_MS = 280;
    const TAP_MS = 260;
    const TWO_TAP_MS = 320;
    const isDirect = mode === 'direct' && !sess.mouseLocked;

    if (event.type === TouchType.Down) {
      for (let i = 0; i < event.changedTouches.length; i++) {
        const t = event.changedTouches[i];
        this.touchMap.set(t.id, { id: t.id, x: t.x, y: t.y });
      }
      const count = this.touchMap.size;
      if (count === 1 && (this.gKind === 'none' || this.gKind === 'done')) {
        const p = Array.from(this.touchMap.values())[0];
        this.gKind = 'one';
        this.gMaxFingers = 1;
        this.gStartX = p.x;
        this.gStartY = p.y;
        this.gStartT = now;
        this.gLastX = p.x;
        this.gLastY = p.y;
        this.gLastT = now;
        this.gMoved = false;
        this.gLongFired = false;
        this.gDragging = false;
        this.gDoubleTapDrag = false;
        this.cancelLongTimer();

        if (isDirect) {
          const norm = this.toNormalized(p.x, p.y);
          this.syncCursor(norm.x, norm.y);
          this.ctl.sendInput([InputBuilder.mouseMove(norm.x, norm.y)]);
          this.gLongTimer = setTimeout(() => {
            this.gLongTimer = -1;
            if (this.gKind === 'one' && !this.gMoved && !this.gDragging) {
              this.gLongFired = true;
              this.ctl.sendInput([
                InputBuilder.mouseMove(this.localCursorX, this.localCursorY),
                InputBuilder.mouseButton('right', true),
                InputBuilder.mouseButton('right', false),
              ]);
            }
          }, LONG_MS);
        } else {
          this.gDoubleTapDrag = !sess.mouseLocked &&
            (now - this.gLastTapT < DOUBLE_TAP_MS) &&
            (Math.hypot(p.x - this.gLastTapX, p.y - this.gLastTapY) < 28);
          if (!this.gDoubleTapDrag && !sess.mouseLocked) {
            this.gLongTimer = setTimeout(() => {
              this.gLongTimer = -1;
              if (this.gKind === 'one' && !this.gMoved && !this.gDragging) {
                this.gLongFired = true;
                this.ctl.sendInput([
                  InputBuilder.mouseMove(this.localCursorX, this.localCursorY),
                  InputBuilder.mouseButton('right', true),
                  InputBuilder.mouseButton('right', false),
                ]);
              }
            }, LONG_MS);
          }
        }
      } else if (count >= 2) {
        this.cancelLongTimer();
        this.gMaxFingers = Math.max(this.gMaxFingers, count);
        if (this.gDragging) {
          this.gDragging = false;
          this.ctl.sendInput([InputBuilder.mouseButton('left', false)]);
        }
        if (this.gKind === 'one' && count === 2) {
          const pts = Array.from(this.touchMap.values());
          const cx = (pts[0].x + pts[1].x) / 2;
          const cy = (pts[0].y + pts[1].y) / 2;
          const span = Math.hypot(pts[1].x - pts[0].x, pts[1].y - pts[0].y);
          this.gKind = 'two';
          this.gTwoStartT = now;
          this.gTwoStartCx = cx;
          this.gTwoStartCy = cy;
          this.gTwoStartSpan = span;
          this.gTwoLastCx = cx;
          this.gTwoLastCy = cy;
          this.gTwoLastSpan = span;
          this.gTwoKind = 0;
          this.gTwoMoved = this.gMoved;
          this.wheelAccX = 0;
          this.wheelAccY = 0;
        }
      }
      return;
    }

    if (event.type === TouchType.Move) {
      for (let i = 0; i < event.changedTouches.length; i++) {
        const t = event.changedTouches[i];
        this.touchMap.set(t.id, { id: t.id, x: t.x, y: t.y });
      }
      const pts = Array.from(this.touchMap.values());
      if (this.gKind === 'one' && pts.length >= 1) {
        const p = pts[0];
        const dx = p.x - this.gLastX;
        const dy = p.y - this.gLastY;
        const dt = Math.max(1, now - this.gLastT);
        if (!this.gMoved && Math.hypot(p.x - this.gStartX, p.y - this.gStartY) > SLOP_VP) {
          this.gMoved = true;
          this.cancelLongTimer();
          if (isDirect && !this.gLongFired) {
            const startNorm = this.toNormalized(this.gStartX, this.gStartY);
            this.syncCursor(startNorm.x, startNorm.y);
            this.ctl.sendInput([
              InputBuilder.mouseMove(startNorm.x, startNorm.y),
              InputBuilder.mouseButton('left', true),
            ]);
            this.gDragging = true;
          } else if (!isDirect && this.gDoubleTapDrag) {
            this.ctl.sendInput([
              InputBuilder.mouseMove(this.localCursorX, this.localCursorY),
              InputBuilder.mouseButton('left', true),
            ]);
            this.gDragging = true;
          }
        }
        this.gLastX = p.x;
        this.gLastY = p.y;
        this.gLastT = now;
        if (!this.gMoved) return;

        if (isDirect) {
          if (this.gDragging) {
            const norm = this.toNormalized(p.x, p.y);
            this.syncCursor(norm.x, norm.y);
            this.ctl.sendInput([InputBuilder.mouseMove(norm.x, norm.y)]);
          }
        } else {
          const speed = Math.hypot(dx, dy) / dt;
          const gain = this.accelGain(speed);
          if (sess.mouseLocked) {
            this.ctl.sendInput([InputBuilder.mouseDelta(dx * gain * 2, dy * gain * 2)]);
          } else {
            const r = this.computeVideoFrameRect();
            const nextX = this.localCursorX + (dx * gain) / Math.max(1, r.w);
            const nextY = this.localCursorY + (dy * gain) / Math.max(1, r.h);
            this.syncCursor(nextX, nextY);
            this.followZoomCursor();
            this.ctl.sendInput([InputBuilder.mouseMove(this.localCursorX, this.localCursorY)]);
          }
        }
      } else if (this.gKind === 'two' && pts.length >= 2) {
        const cx = (pts[0].x + pts[1].x) / 2;
        const cy = (pts[0].y + pts[1].y) / 2;
        const span = Math.hypot(pts[1].x - pts[0].x, pts[1].y - pts[0].y);
        if (this.gTwoKind === 0) {
          if (Math.abs(span - this.gTwoStartSpan) > 12) {
            this.gTwoKind = 2;
            this.gTwoMoved = true;
          } else if (Math.hypot(cx - this.gTwoStartCx, cy - this.gTwoStartCy) > 6) {
            // 画面处于放大状态时，双指滑动优先用于拖拽平移视野（同时仍可继续捏合缩放）
            this.gTwoKind = this.viewZoom > 1.02 ? 2 : 1;
            this.gTwoMoved = true;
          }
        }
        const dx = cx - this.gTwoLastCx;
        const dy = cy - this.gTwoLastCy;
        const prevSpan = this.gTwoLastSpan;
        this.gTwoLastCx = cx;
        this.gTwoLastCy = cy;
        this.gTwoLastSpan = span;
        if (this.gTwoKind === 2) {
          const factor = prevSpan > 1 && span > 1 ? span / prevSpan : 1.0;
          this.zoomAround(factor, cx, cy, dx, dy);
        } else if (this.gTwoKind === 1) {
          const scale = 1.8;
          this.wheelAccY += dy * scale;
          this.wheelAccX -= dx * scale;
          const ix = Math.trunc(this.wheelAccX);
          const iy = Math.trunc(this.wheelAccY);
          if (ix !== 0 || iy !== 0) {
            this.wheelAccX -= ix;
            this.wheelAccY -= iy;
            this.ctl.sendInput([InputBuilder.wheel(ix, iy)]);
          }
        }
      }
      return;
    }

    if (event.type === TouchType.Up || event.type === TouchType.Cancel) {
      const isCancel = event.type === TouchType.Cancel;
      for (let i = 0; i < event.changedTouches.length; i++) {
        this.touchMap.delete(event.changedTouches[i].id);
      }
      const remaining = this.touchMap.size;
      this.cancelLongTimer();

      if (this.gKind === 'one' && remaining === 0) {
        if (this.gDragging) {
          this.gDragging = false;
          this.ctl.sendInput([InputBuilder.mouseButton('left', false)]);
        } else if (!isCancel && !this.gLongFired) {
          if (isDirect && (now - this.gStartT) < 320 && !this.gMoved) {
            const startNorm = this.toNormalized(this.gStartX, this.gStartY);
            this.syncCursor(startNorm.x, startNorm.y);
            this.ctl.sendInput([
              InputBuilder.mouseMove(startNorm.x, startNorm.y),
              InputBuilder.mouseButton('left', true),
              InputBuilder.mouseButton('left', false),
            ]);
          } else if (!isDirect && !this.gMoved && (now - this.gStartT) < TAP_MS) {
            if (sess.mouseLocked) {
              this.ctl.sendInput([
                InputBuilder.mouseButton('left', true),
                InputBuilder.mouseButton('left', false),
              ]);
            } else {
              this.ctl.sendInput([
                InputBuilder.mouseMove(this.localCursorX, this.localCursorY),
                InputBuilder.mouseButton('left', true),
                InputBuilder.mouseButton('left', false),
              ]);
            }
            this.gLastTapT = now;
            this.gLastTapX = this.gStartX;
            this.gLastTapY = this.gStartY;
          }
        }
        this.gKind = 'none';
      } else if (this.gKind === 'two') {
        if (!isCancel && !this.gTwoMoved && this.gMaxFingers === 2 && (now - this.gTwoStartT) < TWO_TAP_MS) {
          if (isDirect) {
            const norm = this.toNormalized(this.gTwoStartCx, this.gTwoStartCy);
            this.syncCursor(norm.x, norm.y);
          }
          if (sess.mouseLocked) {
            this.ctl.sendInput([
              InputBuilder.mouseButton('right', true),
              InputBuilder.mouseButton('right', false),
            ]);
          } else {
            this.ctl.sendInput([
              InputBuilder.mouseMove(this.localCursorX, this.localCursorY),
              InputBuilder.mouseButton('right', true),
              InputBuilder.mouseButton('right', false),
            ]);
          }
        }
        this.gKind = remaining === 0 ? 'none' : 'done';
      } else if (remaining === 0) {
        if (this.gDragging) {
          this.gDragging = false;
          this.ctl.sendInput([InputBuilder.mouseButton('left', false)]);
        }
        this.gKind = 'none';
      }
    }
  }

  private cyclePreset(): void {
    const cur = this.ctl.getSettings().preset;
    const idx = QUALITY_PRESETS.findIndex((p) => p.id === cur);
    const next = QUALITY_PRESETS[(idx + 1) % QUALITY_PRESETS.length].id as PresetId;
    this.ctl.applyQualityPreset(next);
    promptAction.showToast({ message: `画质已切为 ${QUALITY_PRESETS[(idx + 1) % QUALITY_PRESETS.length].label}` });
  }

  private cycleCodec(): void {
    const codecs: CodecId[] = ['h264', 'h265', 'av1'];
    const cur = this.ctl.getSettings().codec;
    const next = codecs[(codecs.indexOf(cur) + 1) % codecs.length];
    this.ctl.applyQualityPreset(this.ctl.getSettings().preset, next);
    promptAction.showToast({ message: `编码已切换为 ${next.toUpperCase()}` });
  }

  private canSendShortcut(): boolean {
    const sess = this.session;
    return !!sess && sess.kind === 'desktop' && sess.phase === 'live' && !sess.viewOnly;
  }

  private forwardHardwareKey(ev: KeyEvent): boolean {
    const code = mapOhosKeyCodeToW3c(ev.keyCode);
    if (!code || !this.canSendShortcut()) return false;
    const down = ev.type === KeyType.Down;
    const index = this.hardwareKeys.indexOf(code);
    if (down && index < 0) this.hardwareKeys.push(code);
    if (!down && index < 0) return false;
    if (!down) this.hardwareKeys.splice(index, 1);
    this.ctl.sendInput([InputBuilder.key(code, down)]);
    return true;
  }

  private releaseHardwareKeys(): void {
    // 系统接管焦点时可能收不到抬键事件，逆序松开远端仍按住的键。
    if (this.hardwareKeys.length && this.canSendShortcut()) {
      this.ctl.sendInput(this.hardwareKeys.reverse().map((code: string) => InputBuilder.key(code, false)));
    }
    this.hardwareKeys = [];
  }

  private sendMacSwitch(code: 'Backquote' | 'Tab'): void {
    if (this.session?.platform !== 'mac' || !this.canSendShortcut()) return;
    this.commitPendingChar();
    this.clearPinyin();
    // Mac 的窗口切换使用 ~ 键的原始键码，额外加 Shift 会反向切换。
    const commandHeld = this.hardwareKeys.includes('MetaLeft') || this.hardwareKeys.includes('MetaRight');
    this.ctl.sendInput(InputBuilder.chord(commandHeld ? [code] : ['MetaLeft', code]));
  }

  private shortcutModifier(): string {
    return this.session?.platform === 'mac' ? 'MetaLeft' : 'ControlLeft';
  }

  private shortcutLabel(key: string): string {
    return `${this.session?.platform === 'mac' ? 'Cmd' : 'Ctrl'}+${key}`;
  }

  private sendRemoteShortcut(key: string): boolean {
    if (!this.canSendShortcut()) return false;
    this.ctl.sendInput(InputBuilder.chord([this.shortcutModifier(), `Key${key}`]));
    return true;
  }

  private copyRemoteSelection(): void {
    if (!this.sendRemoteShortcut('C')) {
      promptAction.showToast({ message: '当前会话不能复制' });
    }
  }

  private pasteRemoteClipboard(): void {
    if (!this.sendRemoteShortcut('V')) {
      promptAction.showToast({ message: '当前会话不能粘贴' });
    }
  }

  private pastePhoneClipboard(): void {
    const sess = this.session;
    if (!this.canSendShortcut() || !sess) {
      promptAction.showToast({ message: '当前会话不能粘贴' });
      return;
    }
    const handle = sess.handle;
    const sid = sess.sid;
    pasteboard.getSystemPasteboard().getData().then((data: pasteboard.PasteData) => {
      const current = this.session;
      if (!current || current.handle !== handle || current.sid !== sid || !this.canSendShortcut()) return;
      const txt = data.getPrimaryText();
      if (txt && txt.length > 0) {
        this.ctl.sendClipboardText(txt);
        this.sendRemoteShortcut('V');
        promptAction.showToast({ message: '已粘贴手机剪贴板文字' });
      } else {
        promptAction.showToast({ message: '手机剪贴板没有文字，文件请拖到远程画面' });
      }
    }).catch(() => {
      promptAction.showToast({ message: '读取剪贴板失败或为空' });
    });
  }

  private pinyinLabel(): string {
    if (!this.pinyin.keys) return this.padLayout === 't9' ? '拼音 · 例如 64426 你好' : '输入拼音，ü 用 v';
    if (this.padLayout === 'qwerty') return this.pinyin.keys;
    const first = this.pinyin.pages[this.candidatePage]?.[0];
    const digits = this.pinyin.keys.length > 9 ? '…' + this.pinyin.keys.slice(-8) : this.pinyin.keys;
    return first ? digits + '  ' + first.spelling : digits;
  }

  @Builder
  MacSwitchKey(code: 'Backquote' | 'Tab', shortLabel: string, label: string, compact: boolean) {
    Text(compact ? shortLabel : label)
      .accessibilityText(label)
      .fontSize(compact ? 10 : 11)
      .fontColor('#D5E2FF')
      .textAlign(TextAlign.Center)
      .width(compact ? 32 : 96)
      .height(compact ? 22 : 26)
      .backgroundColor('#293652')
      .borderRadius(compact ? 5 : 13)
      .enabled(this.canSendShortcut())
      .opacity(this.canSendShortcut() ? 1 : 0.5)
      .onClick(() => this.sendMacSwitch(code))
  }

  @Builder
  MacSwitchKeys(compact: boolean) {
    if (this.session?.platform === 'mac') {
      this.MacSwitchKey('Backquote', '窗口', '切窗口 Cmd+~', compact)
      this.MacSwitchKey('Tab', '应用', '切应用 Cmd+Tab', compact)
    }
  }

  @Builder
  QwertyShortcuts() {
    Row({ space: 4 }) {
      Text('Esc').fontSize(10).fontColor('#E6EAF2').textAlign(TextAlign.Center).layoutWeight(1).height(22)
        .backgroundColor('#1E2535').borderRadius(5)
        .onClick(() => this.ctl.sendInput(InputBuilder.chord(['Escape'])))
      Text('Tab').fontSize(10).fontColor('#E6EAF2').textAlign(TextAlign.Center).layoutWeight(1).height(22)
        .backgroundColor('#1E2535').borderRadius(5)
        .onClick(() => this.ctl.sendInput(InputBuilder.chord(['Tab'])))
      this.MacSwitchKeys(true)
      Text('←').fontSize(11).fontColor('#E6EAF2').textAlign(TextAlign.Center).layoutWeight(1).height(22)
        .backgroundColor('#1E2535').borderRadius(5)
        .onClick(() => this.ctl.sendInput(InputBuilder.chord(['ArrowLeft'])))
      Text('→').fontSize(11).fontColor('#E6EAF2').textAlign(TextAlign.Center).layoutWeight(1).height(22)
        .backgroundColor('#1E2535').borderRadius(5)
        .onClick(() => this.ctl.sendInput(InputBuilder.chord(['ArrowRight'])))
      Text(this.shortcutLabel('C')).fontSize(10).fontColor('#E6EAF2').textAlign(TextAlign.Center).layoutWeight(1).height(22)
        .backgroundColor('#1E2535').borderRadius(5)
        .onClick(() => this.copyRemoteSelection())
      Text(this.shortcutLabel('V')).fontSize(10).fontColor('#E6EAF2').textAlign(TextAlign.Center).layoutWeight(1).height(22)
        .backgroundColor('#1E2535').borderRadius(5)
        .onClick(() => this.pasteRemoteClipboard())
      Text('粘贴').fontSize(10).fontColor('#E6EAF2').textAlign(TextAlign.Center).layoutWeight(1).height(22)
        .backgroundColor('#1E2535').borderRadius(5)
        .onClick(() => this.pastePhoneClipboard())
    }
    .width('100%')
    .height(this.padMode === '拼音' ? 28 : 22)
  }

  @Builder
  PinyinBar() {
    Row({ space: 4 }) {
      Text(this.pinyinLabel())
        .fontSize(12)
        .fontColor(this.pinyin.keys ? '#D5E2FF' : '#AAB8D5')
        .layoutWeight(1)
        .maxLines(1)
        .textOverflow({ overflow: TextOverflow.Ellipsis })
      if (this.pinyin.keys) {
        Text('清空').fontSize(11).fontColor('#AFCAFF').height(25)
          .padding({ left: 4, right: 4 })
          .onClick(() => this.clearPinyin())
      }
      if (this.pinyin.pages.length > 1) {
        Text('‹').fontSize(18).fontColor(this.candidatePage > 0 ? '#FFFFFF' : '#69748A')
          .textAlign(TextAlign.Center).width(28).height(25).backgroundColor('#293652').borderRadius(5)
          .onClick(() => { if (this.candidatePage > 0) this.candidatePage--; })
        Text('›').fontSize(18).fontColor(this.candidatePage + 1 < this.pinyin.pages.length ? '#FFFFFF' : '#69748A')
          .textAlign(TextAlign.Center).width(28).height(25).backgroundColor('#293652').borderRadius(5)
          .onClick(() => { if (this.candidatePage + 1 < this.pinyin.pages.length) this.candidatePage++; })
      }
    }
    .width('100%')
    .height(25)
  }

  @Builder
  PinyinCandidates() {
    Row({ space: 3 }) {
      if (this.pinyin.pages.length === 0) {
        Text('请继续输入拼音').fontSize(11).fontColor('#AAB8D5')
      } else {
        ForEach(this.pinyin.pages[this.candidatePage], (item: PinyinCandidate, idx: number) => {
          Text(item.text)
            .fontSize(15)
            .maxLines(1)
            .fontColor('#FFFFFF')
            .textAlign(TextAlign.Center)
            .layoutWeight(item.text.length + 1)
            .height(27)
            .backgroundColor(idx === 0 ? '#416BCA' : '#293652')
            .borderRadius(6)
            .onClick(() => this.pickPinyin(item))
        }, (item: PinyinCandidate, idx: number) => this.pinyin.keys + ':' + idx + ':' + item.text)
      }
    }
    .width('100%')
    .height(28)
  }

  build() {
    Stack({ alignContent: Alignment.TopStart }) {
      // 视频表面容器
      Stack() {
        XComponent({
          id: 'airhand_remote_surface',
          type: XComponentType.SURFACE,
          controller: this.xController,
        })
          .onLoad(() => {
            this.surfaceLoaded = true;
            this.lastSurfW = 0;
            this.lastSurfH = 0;
            this.syncSurfaceRect();
            const sid = this.xController.getXComponentSurfaceId();
            this.ctl.attachSurface(sid);
          })
          .onDestroy(() => {
            this.cancelDrop();
            this.surfaceLoaded = false;
            this.ctl.detachSurface();
          })
          .width(this.computeBaseVideoRect().w)
          .height(this.computeBaseVideoRect().h)
          .scale({ x: this.viewZoom, y: this.viewZoom, centerX: 0, centerY: 0 })
          .position({
            x: this.computeBaseVideoRect().left + this.viewPanX - this.rootOffsetX,
            y: this.computeBaseVideoRect().top + this.viewPanY - this.rootOffsetY,
          })
          .expandSafeArea([SafeAreaType.SYSTEM, SafeAreaType.CUTOUT], [SafeAreaEdge.TOP, SafeAreaEdge.BOTTOM, SafeAreaEdge.START, SafeAreaEdge.END])

        // 触控板模式下的本地虚拟指针
        if (this.session && this.session.mouseMode === 'touchpad' && this.session.cursorVisible && !this.session.cursorInFrame) {
          Circle({ width: 12, height: 12 })
            .fill('#CCFFFFFF')
            .stroke('#0F1219')
            .strokeWidth(2)
            .position({
              x: this.computeVideoFrameRect().left - this.rootOffsetX + this.localCursorX * this.computeVideoFrameRect().w - 6,
              y: this.computeVideoFrameRect().top - this.rootOffsetY + this.localCursorY * this.computeVideoFrameRect().h - 6,
            })
            .hitTestBehavior(HitTestMode.None)
        }
      }
      .width('100%')
      .height('100%')
      .backgroundColor('#000000')
      .expandSafeArea([SafeAreaType.SYSTEM, SafeAreaType.CUTOUT], [SafeAreaEdge.TOP, SafeAreaEdge.BOTTOM, SafeAreaEdge.START, SafeAreaEdge.END])
      .onAreaChange((_oldVal: Area, newVal: Area) => {
        this.viewWidth = Number(newVal.width);
        this.viewHeight = Number(newVal.height);
        this.rootOffsetX = Number(newVal.globalPosition.x ?? 0);
        this.rootOffsetY = Number(newVal.globalPosition.y ?? 0);
        if (this.mainWin) {
          this.refreshWindowSize(this.mainWin);
        }
        this.syncSurfaceRect();
        if (this.padOpen && this.padX >= 0 && this.padY >= 0) {
          this.clampPadPos(this.padX, this.padY);
        }
      })
      .allowDrop(DROP_TYPES)
      .onDragEnter((event: DragEvent) => this.dragOver(event))
      .onDragMove((event: DragEvent) => this.dragOver(event))
      .onDragLeave(() => { this.dropHover = false; })
      .onDrop((event: DragEvent) => { this.dropOnDesktop(event); })
      .onTouch((ev: TouchEvent) => {
        if (this.dropBusy && ev.type === TouchType.Down) this.cancelDrop();
        this.handleTouchEvent(ev);
      })
      .focusable(true)
      .defaultFocus(true)
      .focusOnTouch(true)
      .onKeyEvent((ev: KeyEvent): boolean => this.forwardHardwareKey(ev))
      .onBlur(() => this.releaseHardwareKeys())

      if (this.dropHover || this.dropBusy) {
        Text(this.dropBusy ? '正在等待远端接收文件…' : '松开，在远程桌面或当前文件夹粘贴')
          .fontSize(15)
          .fontColor('#FFFFFF')
          .padding({ left: 18, right: 18, top: 10, bottom: 10 })
          .backgroundColor('#E6222A3A')
          .borderRadius(12)
          .position({ x: '50%', y: '50%' })
          .translate({ x: '-50%', y: '-50%' })
          .hitTestBehavior(HitTestMode.None)
      }

      // 状态条（断开/重连提示）
      if (this.session && this.session.phase !== 'live') {
        Column({ space: 6 }) {
          Text(
            this.session.phase === 'connecting'
              ? '正在建立远控连接…'
              : this.session.phase === 'waitingHost'
                ? '对方离线，等待上线中…'
                : this.session.phase === 'reconnecting'
                  ? '连接中断，正在自动重连…'
                  : formatProblem(this.session.problem),
          )
            .fontSize(14)
            .fontColor('#FFFFFF')
            .fontWeight(FontWeight.Medium)
        }
        .padding({ left: 16, right: 16, top: 10, bottom: 10 })
        .backgroundColor('#CC161B26')
        .borderRadius(12)
        .position({ x: 16, y: 56 })
      }

      // 可拖动、可收起的悬浮控制菜单 / 悬浮球
      if (!this.imeActive) {
        if (!this.toolbarOpen) {
          Row({ space: 6 }) {
            Text('⋮⋮')
              .fontSize(12)
              .fontColor('#9AA4BC')
              .padding({ left: 2, right: 2 })
            Button(this.session?.stats ? `菜单 · ${Math.round(this.session.stats.fps)}fps` : '菜单')
              .height(28)
              .fontSize(11)
              .backgroundColor('#CC1B2230')
              .fontColor('#FFFFFF')
              .borderRadius(14)
              .onClick(() => {
                this.toolbarOpen = true;
                this.clampCtrlPos(this.ctrlX, this.ctrlY);
              })
            Button('键盘')
              .height(28)
              .fontSize(11)
              .backgroundColor('#CC2E4380')
              .fontColor('#FFFFFF')
              .borderRadius(14)
              .onClick(() => this.toggleIme())
            if (this.viewZoom > 1.02) {
              Button(`${this.viewZoom.toFixed(1)}x 还原`)
                .height(28)
                .fontSize(11)
                .backgroundColor('#CC283E58')
                .fontColor('#9AC0FF')
                .borderRadius(14)
                .onClick(() => this.resetZoom())
            }
          }
          .padding({ left: 8, right: 6, top: 4, bottom: 4 })
          .backgroundColor('#AA111622')
          .borderRadius(18)
          .border({ width: 1, color: '#33FFFFFF' })
          .position({ x: this.ctrlX, y: this.ctrlY })
          .gesture(
            PanGesture({ distance: 4 })
              .onActionStart(() => {
                this.ctrlDragStartX = this.ctrlX;
                this.ctrlDragStartY = this.ctrlY;
              })
              .onActionUpdate((ev: GestureEvent) => {
                this.clampCtrlPos(this.ctrlDragStartX + ev.offsetX, this.ctrlDragStartY + ev.offsetY);
              })
          )
        } else if (this.session) {
          Column({ space: 8 }) {
            // 顶部拖拽条 + 状态 + 收起/键盘按钮
            Row({ space: 6 }) {
              Text('⋮⋮')
                .fontSize(13)
                .fontColor('#8E97AD')
                .padding({ left: 2, right: 2 })
              if (this.session.stats) {
                Text(`${Math.round(this.session.stats.fps)}fps · ${Math.round(this.session.stats.kbps)}kbps · ${this.session.stats.direct ? '直连' : '中转'}`)
                  .fontSize(11)
                  .fontColor('#D5D8E2')
              } else {
                Text('控制面板')
                  .fontSize(11)
                  .fontColor('#D5D8E2')
              }
              Blank()
              if (this.session.clipboardOffer) {
                Button(`文件(${this.session.clipboardOffer.items.length})`)
                  .height(26)
                  .fontSize(11)
                  .backgroundColor('#35D49A')
                  .fontColor('#0F1219')
                  .borderRadius(13)
                  .onClick(() => {
                    router.pushUrl({ url: 'pages/FileTransferPage' }).catch(() => {});
                  })
              }
              Button('键盘')
                .height(26)
                .fontSize(11)
                .backgroundColor('#4D7CFE')
                .fontColor('#FFFFFF')
                .borderRadius(13)
                .onClick(() => this.openFloatingPad())
              Button('收起')
                .height(26)
                .fontSize(11)
                .backgroundColor('#262C3B')
                .fontColor('#D5D8E2')
                .borderRadius(13)
                .onClick(() => {
                  this.toolbarOpen = false;
                  this.clampCtrlPos(this.ctrlX, this.ctrlY);
                })
            }
            .width('100%')

            Scroll() {
              Row({ space: 8 }) {
                Button('断开')
                  .height(30)
                  .fontSize(12)
                  .backgroundColor('#B8323E')
                  .fontColor('#FFFFFF')
                  .onClick(() => {
                    this.ctl.disconnectSession();
                    router.back();
                  })

                Button(this.session.mouseMode === 'touchpad' ? '模式:触控板' : this.session.mouseMode === 'direct' ? '模式:直触' : '模式:触屏')
                  .height(30)
                  .fontSize(12)
                  .backgroundColor('#222A3A')
                  .fontColor('#FFFFFF')
                  .onClick(() => {
                    const order: MouseMode[] = ['touchpad', 'direct', 'touch'];
                    const cur = this.session?.mouseMode ?? 'touchpad';
                    const next = order[(order.indexOf(cur) + 1) % order.length];
                    this.ctl.setMouseMode(next);
                  })

                Button(this.scaleMode === 'fill' ? '画面:铺满' : this.scaleMode === 'fit' ? '画面:等比' : '画面:裁切')
                  .height(30)
                  .fontSize(12)
                  .backgroundColor('#222A3A')
                  .fontColor('#FFFFFF')
                  .onClick(() => this.cycleScaleMode())

                Button('画质')
                  .height(30)
                  .fontSize(12)
                  .backgroundColor('#222A3A')
                  .fontColor('#FFFFFF')
                  .onClick(() => this.cyclePreset())

                Button('编码')
                  .height(30)
                  .fontSize(12)
                  .backgroundColor('#222A3A')
                  .fontColor('#FFFFFF')
                  .onClick(() => this.cycleCodec())

                if (this.session.hello && this.session.hello.displays.length > 1) {
                  Button(`切屏(${this.session.hello.current + 1}/${this.session.hello.displays.length})`)
                    .height(30)
                    .fontSize(12)
                    .backgroundColor('#222A3A')
                    .fontColor('#FFFFFF')
                    .onClick(() => {
                      const displays: DisplayInfo[] = this.session?.hello?.displays ?? [];
                      const curIdx = this.session?.hello?.current ?? 0;
                      const nextIdx = (curIdx + 1) % Math.max(1, displays.length);
                      this.ctl.switchDisplay(nextIdx);
                    })
                }

                Button(this.session.audioEnabled ? '声音开' : '声音关')
                  .height(30)
                  .fontSize(12)
                  .backgroundColor(this.session.audioEnabled ? '#1E4638' : '#222A3A')
                  .fontColor('#FFFFFF')
                  .onClick(() => this.ctl.toggleAudio(!(this.session?.audioEnabled ?? false)))

                if (this.session.privacyState && this.session.privacyState !== 'unavailable' && this.session.privacyState !== 'notAllowed') {
                  Button(this.session.privacyWanted ? '隐私屏开' : '隐私屏关')
                    .height(30)
                    .fontSize(12)
                    .backgroundColor(this.session.privacyWanted ? '#2E4380' : '#222A3A')
                    .fontColor('#FFFFFF')
                    .onClick(() => this.ctl.togglePrivacy(!(this.session?.privacyWanted ?? false)))
                }

                Button('传文件')
                  .height(30)
                  .fontSize(12)
                  .backgroundColor('#222A3A')
                  .fontColor('#FFFFFF')
                  .onClick(() => {
                    router.pushUrl({ url: 'pages/FileTransferPage' }).catch(() => {});
                  })

                Button('粘贴剪贴板')
                  .height(30)
                  .fontSize(12)
                  .backgroundColor('#222A3A')
                  .fontColor('#FFFFFF')
                  .onClick(() => this.pastePhoneClipboard())
              }
            }
            .scrollable(ScrollDirection.Horizontal)
            .scrollBar(BarState.Off)

            // 常用快捷键条
            Scroll() {
              Row({ space: 6 }) {
                this.MacSwitchKeys(false)
                Button('Esc').height(26).fontSize(11).backgroundColor('#1A202C').fontColor('#E6EAF2')
                  .onClick(() => this.ctl.sendInput(InputBuilder.chord(['Escape'])))
                Button('Tab').height(26).fontSize(11).backgroundColor('#1A202C').fontColor('#E6EAF2')
                  .onClick(() => this.ctl.sendInput(InputBuilder.chord(['Tab'])))
                Button('回车').height(26).fontSize(11).backgroundColor('#1A202C').fontColor('#E6EAF2')
                  .onClick(() => this.ctl.sendInput(InputBuilder.chord(['Enter'])))
                Button('退格').height(26).fontSize(11).backgroundColor('#1A202C').fontColor('#E6EAF2')
                  .onClick(() => this.ctl.sendInput(InputBuilder.chord(['Backspace'])))
                Button(this.shortcutLabel('C')).height(26).fontSize(11).backgroundColor('#1A202C').fontColor('#E6EAF2')
                  .onClick(() => this.copyRemoteSelection())
                Button(this.shortcutLabel('V')).height(26).fontSize(11).backgroundColor('#1A202C').fontColor('#E6EAF2')
                  .onClick(() => this.pasteRemoteClipboard())
                Button('Win/Cmd').height(26).fontSize(11).backgroundColor('#1A202C').fontColor('#E6EAF2')
                  .onClick(() => this.ctl.sendInput(InputBuilder.chord(['MetaLeft'])))
                Button('Ctrl+Alt+Del').height(26).fontSize(11).backgroundColor('#38232A').fontColor('#FF9AA2')
                  .onClick(() => this.ctl.sendInput(InputBuilder.chord(['ControlLeft', 'AltLeft', 'Delete'])))
              }
            }
            .scrollable(ScrollDirection.Horizontal)
            .scrollBar(BarState.Off)
          }
          .width(Math.min(560, Math.max(300, this.viewWidth - 24)))
          .padding(10)
          .backgroundColor('#E0131824')
          .borderRadius(14)
          .border({ width: 1, color: '#33FFFFFF' })
          .position({ x: this.ctrlX, y: this.ctrlY })
          .gesture(
            PanGesture({ distance: 6 })
              .onActionStart(() => {
                this.ctrlDragStartX = this.ctrlX;
                this.ctrlDragStartY = this.ctrlY;
              })
              .onActionUpdate((ev: GestureEvent) => {
                this.clampCtrlPos(this.ctrlDragStartX + ev.offsetX, this.ctrlDragStartY + ev.offsetY);
              })
          )
        }
      }

      // 默认紧凑可拖动 4 方形 9 宫格悬浮键盘（支持一键切到更宽的 26 键或系统输入法）
      if (this.padOpen && !this.imeActive && this.session) {
        Column({ space: 5 }) {
          // 顶部拖拽栏 + 9宫格/26键切换 + 模式切换 + 切换系统输入法 + 关闭
          Row({ space: 4 }) {
            Text(this.padLayout === 't9' ? '⋮⋮ 9宫格' : '⋮⋮ 26键')
              .fontSize(11)
              .fontColor('#CBD3E6')
              .fontWeight(FontWeight.Medium)
            Blank()
            Text(this.padLayout === 't9' ? '26键' : '9宫格')
              .fontSize(10)
              .fontColor('#FFFFFF')
              .backgroundColor('#3A5A9C')
              .padding({ left: 7, right: 7, top: 3, bottom: 3 })
              .borderRadius(6)
              .onClick(() => this.togglePadLayout())
            Text(this.padMode === '拼音' ? '英文' : '中文')
              .fontSize(11)
              .fontColor('#FFFFFF')
              .backgroundColor(this.padMode === '拼音' ? '#314474' : '#416BCA')
              .padding({ left: 7, right: 7, top: 3, bottom: 3 })
              .borderRadius(6)
              .onClick(() => this.toggleChinese())
            Text('系统')
              .fontSize(10)
              .fontColor('#D5E2FF')
              .backgroundColor('#242D42')
              .padding({ left: 7, right: 7, top: 3, bottom: 3 })
              .borderRadius(6)
              .onClick(() => this.switchToSystemIme())
            Text('×')
              .fontSize(12)
              .fontColor('#D5D8E2')
              .textAlign(TextAlign.Center)
              .width(22)
              .height(22)
              .backgroundColor('#262C3B')
              .borderRadius(6)
              .onClick(() => this.closeFloatingPad())
          }
          .width('100%')
          .height(24)

          if (this.padMode === '拼音') {
            this.PinyinBar()
          }

          if (this.pinyin.keys.length > 0) {
            this.PinyinCandidates()
          } else if (this.padLayout === 't9') {
            // 候选/快捷行：多击选字或常用远程键
            Row({ space: 4 }) {
              if (this.pendingChoices.length > 0) {
                ForEach(this.pendingChoices, (ch: string, idx: number) => {
                  Text(ch)
                    .fontSize(12)
                    .fontWeight(idx === this.pendingIndex ? FontWeight.Bold : FontWeight.Normal)
                    .fontColor('#FFFFFF')
                    .textAlign(TextAlign.Center)
                    .constraintSize({ minWidth: 24 })
                    .height(24)
                    .padding({ left: 5, right: 5 })
                    .backgroundColor(idx === this.pendingIndex ? '#4D7CFE' : '#252E42')
                    .borderRadius(6)
                    .onClick(() => this.pickPendingChoice(idx))
                })
              } else {
                Text('Esc')
                  .fontSize(10)
                  .fontColor('#E6EAF2')
                  .textAlign(TextAlign.Center)
                  .layoutWeight(1)
                  .height(24)
                  .backgroundColor('#1E2535')
                  .borderRadius(6)
                  .onClick(() => {
                    this.commitPendingChar();
                    this.ctl.sendInput(InputBuilder.chord(['Escape']));
                  })
                Text('Tab')
                  .fontSize(10)
                  .fontColor('#E6EAF2')
                  .textAlign(TextAlign.Center)
                  .layoutWeight(1)
                  .height(24)
                  .backgroundColor('#1E2535')
                  .borderRadius(6)
                  .onClick(() => {
                    this.commitPendingChar();
                    this.ctl.sendInput(InputBuilder.chord(['Tab']));
                  })
                this.MacSwitchKeys(true)
                Text('←')
                  .fontSize(11)
                  .fontColor('#E6EAF2')
                  .textAlign(TextAlign.Center)
                  .layoutWeight(1)
                  .height(24)
                  .backgroundColor('#1E2535')
                  .borderRadius(6)
                  .onClick(() => {
                    this.commitPendingChar();
                    this.ctl.sendInput(InputBuilder.chord(['ArrowLeft']));
                  })
                Text('→')
                  .fontSize(11)
                  .fontColor('#E6EAF2')
                  .textAlign(TextAlign.Center)
                  .layoutWeight(1)
                  .height(24)
                  .backgroundColor('#1E2535')
                  .borderRadius(6)
                  .onClick(() => {
                    this.commitPendingChar();
                    this.ctl.sendInput(InputBuilder.chord(['ArrowRight']));
                  })
                Text('粘贴')
                  .fontSize(10)
                  .fontColor('#E6EAF2')
                  .textAlign(TextAlign.Center)
                  .layoutWeight(1)
                  .height(24)
                  .backgroundColor('#1E2535')
                  .borderRadius(6)
                  .onClick(() => {
                    this.commitPendingChar();
                    this.pastePhoneClipboard();
                  })
              }
            }
            .width('100%')
            .height(this.padMode === '拼音' ? 28 : 26)
          } else {
            this.QwertyShortcuts()
          }

          if (this.padLayout === 't9') {
            // 9 宫格：4 行 × (3 数字字母键 + 1 功能键)
            Column({ space: 4 }) {
              ForEach(T9_KEY_ROWS, (rowKeys: T9KeySpec[], rowIdx: number) => {
                Row({ space: 4 }) {
                  ForEach(rowKeys, (spec: T9KeySpec) => {
                    Column({ space: 1 }) {
                      Text(this.padMode === '拼音' ? this.chineseT9Key(spec.id) : spec.digit)
                        .fontSize(14)
                        .fontWeight(FontWeight.Medium)
                        .fontColor('#FFFFFF')
                        .lineHeight(16)
                      Text(this.padMode === '123' || (this.padMode === '拼音' && this.chineseT9Key(spec.id) !== spec.id)
                        ? ' ' : (this.padMode === 'abc' ? spec.sub.toLowerCase() : spec.sub))
                        .fontSize(8)
                        .fontColor('#9AA4BC')
                        .lineHeight(10)
                    }
                    .width(53)
                    .height(38)
                    .justifyContent(FlexAlign.Center)
                    .backgroundColor(this.pendingKeyId === spec.id ? '#344B80' : '#222A3C')
                    .borderRadius(8)
                    .onClick(() => this.onT9KeyPress(spec))
                  })

                  if (rowIdx === 0) {
                    Column() {
                      Text('⌫')
                        .fontSize(15)
                        .fontColor('#FFFFFF')
                      Text('退格')
                        .fontSize(8)
                        .fontColor('#B8C0D4')
                    }
                    .width(53)
                    .height(38)
                    .justifyContent(FlexAlign.Center)
                    .backgroundColor('#2D364B')
                    .borderRadius(8)
                    .onClick(() => this.handlePadBackspace())
                  } else if (rowIdx === 1) {
                    Column() {
                      Text('␣')
                        .fontSize(14)
                        .fontColor('#FFFFFF')
                      Text(this.pinyin.keys ? '选字' : '空格')
                        .fontSize(8)
                        .fontColor('#B8C0D4')
                    }
                    .width(53)
                    .height(38)
                    .justifyContent(FlexAlign.Center)
                    .backgroundColor('#2D364B')
                    .borderRadius(8)
                    .onClick(() => this.handlePadSpace())
                  } else if (rowIdx === 2) {
                    Column() {
                      Text(this.padMode === '拼音' ? '123' : (this.padMode === '123' && this.returnToChinese ? '拼音' : '⇧'))
                        .fontSize(14)
                        .fontColor('#FFFFFF')
                      Text(this.padMode)
                        .fontSize(8)
                        .fontColor('#9AC0FF')
                    }
                    .width(53)
                    .height(38)
                    .justifyContent(FlexAlign.Center)
                    .backgroundColor('#283757')
                    .borderRadius(8)
                    .onClick(() => this.cyclePadMode())
                  } else {
                    Column() {
                      Text('↵')
                        .fontSize(14)
                        .fontColor('#FFFFFF')
                      Text('回车')
                        .fontSize(8)
                        .fontColor('#DCE6FF')
                    }
                    .width(53)
                    .height(38)
                    .justifyContent(FlexAlign.Center)
                    .backgroundColor('#4D7CFE')
                    .borderRadius(8)
                    .onClick(() => this.handlePadEnter())
                  }
                }
              })
            }
            .width('100%')
          } else {
            // 放宽版 26 键全键盘布局
            Column({ space: 4 }) {
              Row({ space: 3 }) {
                ForEach(
                  this.padMode === '123' ? QWERTY_ROW1_NUM : (this.padMode === 'ABC' ? QWERTY_ROW1_UPPER : QWERTY_ROW1_LOWER),
                  (k: string) => {
                    Text(k)
                      .fontSize(14)
                      .fontWeight(FontWeight.Medium)
                      .fontColor('#FFFFFF')
                      .textAlign(TextAlign.Center)
                      .layoutWeight(1)
                      .height(34)
                      .backgroundColor('#222A3C')
                      .borderRadius(6)
                      .onClick(() => this.sendPadDirectChar(k))
                  }
                )
              }
              .width('100%')

              Row({ space: 3 }) {
                ForEach(
                  this.padMode === '123' ? QWERTY_ROW2_NUM : (this.padMode === 'ABC' ? QWERTY_ROW2_UPPER : QWERTY_ROW2_LOWER),
                  (k: string) => {
                    Text(k)
                      .fontSize(14)
                      .fontWeight(FontWeight.Medium)
                      .fontColor('#FFFFFF')
                      .textAlign(TextAlign.Center)
                      .layoutWeight(1)
                      .height(34)
                      .backgroundColor('#222A3C')
                      .borderRadius(6)
                      .onClick(() => this.sendPadDirectChar(k))
                  }
                )
              }
              .width('100%')
              .padding({ left: 12, right: 12 })

              Row({ space: 3 }) {
                Text(this.padMode === '拼音' ? '？' : (this.padMode === '123' ? '返回' : '⇧'))
                  .fontSize(13)
                  .fontColor(this.padMode === 'ABC' ? '#FFFFFF' : '#9AC0FF')
                  .textAlign(TextAlign.Center)
                  .layoutWeight(1.4)
                  .height(34)
                  .backgroundColor(this.padMode === 'ABC' ? '#3A5A9C' : '#283757')
                  .borderRadius(6)
                  .onClick(() => this.toggleQwertyShiftOrMode())
                ForEach(
                  this.padMode === '123' ? QWERTY_ROW3_NUM : (this.padMode === 'ABC' ? QWERTY_ROW3_UPPER : QWERTY_ROW3_LOWER),
                  (k: string) => {
                    Text(k)
                      .fontSize(14)
                      .fontWeight(FontWeight.Medium)
                      .fontColor('#FFFFFF')
                      .textAlign(TextAlign.Center)
                      .layoutWeight(1)
                      .height(34)
                      .backgroundColor('#222A3C')
                      .borderRadius(6)
                      .onClick(() => this.sendPadDirectChar(k))
                  }
                )
                Text('⌫')
                  .fontSize(14)
                  .fontColor('#FFFFFF')
                  .textAlign(TextAlign.Center)
                  .layoutWeight(1.4)
                  .height(34)
                  .backgroundColor('#2D364B')
                  .borderRadius(6)
                  .onClick(() => this.handlePadBackspace())
              }
              .width('100%')

              Row({ space: 3 }) {
                Text(this.padMode === '123' ? (this.returnToChinese ? '拼音' : 'abc') : '123')
                  .fontSize(11)
                  .fontColor('#FFFFFF')
                  .textAlign(TextAlign.Center)
                  .layoutWeight(1.3)
                  .height(34)
                  .backgroundColor('#2D364B')
                  .borderRadius(6)
                  .onClick(() => this.toggleNumbers())
                Text(this.padMode === '拼音' ? '，' : ',')
                  .fontSize(14)
                  .fontColor('#FFFFFF')
                  .textAlign(TextAlign.Center)
                  .layoutWeight(1)
                  .height(34)
                  .backgroundColor('#222A3C')
                  .borderRadius(6)
                  .onClick(() => this.sendPadDirectChar(this.padMode === '拼音' ? '，' : ','))
                Text(this.pinyin.keys ? '选字' : '空格')
                  .fontSize(11)
                  .fontColor('#D5D8E2')
                  .textAlign(TextAlign.Center)
                  .layoutWeight(3.6)
                  .height(34)
                  .backgroundColor('#222A3C')
                  .borderRadius(6)
                  .onClick(() => this.handlePadSpace())
                Text(this.padMode === '拼音' ? '。' : '.')
                  .fontSize(14)
                  .fontColor('#FFFFFF')
                  .textAlign(TextAlign.Center)
                  .layoutWeight(1)
                  .height(34)
                  .backgroundColor('#222A3C')
                  .borderRadius(6)
                  .onClick(() => this.sendPadDirectChar(this.padMode === '拼音' ? '。' : '.'))
                Text('回车')
                  .fontSize(11)
                  .fontColor('#FFFFFF')
                  .textAlign(TextAlign.Center)
                  .layoutWeight(1.8)
                  .height(34)
                  .backgroundColor('#4D7CFE')
                  .borderRadius(6)
                  .onClick(() => this.handlePadEnter())
              }
              .width('100%')
            }
            .width('100%')
          }
        }
        .width(this.getPadWidth())
        .height(this.getPadHeight())
        .padding(8)
        .backgroundColor('#EB131824')
        .borderRadius(14)
        .border({ width: 1, color: '#3DFFFFFF' })
        .position({
          x: this.padX >= 0 ? this.padX : Math.max(6, this.getFullViewWidth() - this.getPadWidth() - 14),
          y: this.padY >= 0 ? this.padY : Math.max(6, this.getFullViewHeight() - this.getPadHeight() - 14),
        })
        .gesture(
          PanGesture({ distance: 4 })
            .onActionStart(() => {
              this.padDragStartX = this.padX >= 0 ? this.padX : Math.max(6, this.getFullViewWidth() - this.getPadWidth() - 14);
              this.padDragStartY = this.padY >= 0 ? this.padY : Math.max(6, this.getFullViewHeight() - this.getPadHeight() - 14);
            })
            .onActionUpdate((ev: GestureEvent) => {
              this.clampPadPos(this.padDragStartX + ev.offsetX, this.padDragStartY + ev.offsetY);
            })
        )
      }

      // 输入法弹起时悬浮在键盘上方且可任意拖动的快捷辅助条
      if (this.imeActive && this.session) {
        Row({ space: 6 }) {
          Text('⋮⋮')
            .fontSize(12)
            .fontColor('#8E97AD')
            .padding({ left: 2, right: 2 })
          Scroll() {
            Row({ space: 6 }) {
              Button('9宫格').height(28).fontSize(11).backgroundColor('#314474').fontColor('#FFFFFF')
                .onClick(() => {
                  this.closeIme();
                  this.openFloatingPad();
                })
              Button('收起键盘').height(28).fontSize(11).backgroundColor('#4D7CFE').fontColor('#FFFFFF')
                .onClick(() => this.closeIme())
              this.MacSwitchKeys(false)
              Button('Esc').height(28).fontSize(11).backgroundColor('#1A202C').fontColor('#E6EAF2')
                .onClick(() => this.ctl.sendInput(InputBuilder.chord(['Escape'])))
              Button('Tab').height(28).fontSize(11).backgroundColor('#1A202C').fontColor('#E6EAF2')
                .onClick(() => this.ctl.sendInput(InputBuilder.chord(['Tab'])))
              Button('回车').height(28).fontSize(11).backgroundColor('#1A202C').fontColor('#E6EAF2')
                .onClick(() => this.ctl.sendInput(InputBuilder.chord(['Enter'])))
              Button('退格').height(28).fontSize(11).backgroundColor('#1A202C').fontColor('#E6EAF2')
                .onClick(() => this.ctl.sendInput(InputBuilder.chord(['Backspace'])))
              Button(this.shortcutLabel('C')).height(28).fontSize(11).backgroundColor('#1A202C').fontColor('#E6EAF2')
                .onClick(() => this.copyRemoteSelection())
              Button(this.shortcutLabel('V')).height(28).fontSize(11).backgroundColor('#1A202C').fontColor('#E6EAF2')
                .onClick(() => this.pasteRemoteClipboard())
              Button('粘贴剪贴板').height(28).fontSize(11).backgroundColor('#1A202C').fontColor('#E6EAF2')
                .onClick(() => this.pastePhoneClipboard())
            }
          }
          .layoutWeight(1)
          .scrollable(ScrollDirection.Horizontal)
          .scrollBar(BarState.Off)
        }
        .width(Math.min(540, Math.max(280, this.viewWidth - 24)))
        .padding({ left: 8, right: 8, top: 6, bottom: 6 })
        .backgroundColor('#D9131824')
        .borderRadius(12)
        .border({ width: 1, color: '#33FFFFFF' })
        .position({
          x: Math.max(6, Math.min(Math.max(6, this.viewWidth - 300), 12 + this.imeBarDx)),
          y: Math.max(6, Math.min(Math.max(6, this.viewHeight - 44),
            Math.max(46, this.viewHeight - (this.keyboardHeightVp > 0 ? this.keyboardHeightVp : 200) - 46) + this.imeBarDy)),
        })
        .gesture(
          PanGesture({ distance: 4 })
            .onActionStart(() => {
              this.imeBarStartDx = this.imeBarDx;
              this.imeBarStartDy = this.imeBarDy;
            })
            .onActionUpdate((ev: GestureEvent) => {
              this.imeBarDx = this.imeBarStartDx + ev.offsetX;
              this.imeBarDy = this.imeBarStartDy + ev.offsetY;
            })
        )
      }
    }
    .width('100%')
    .height('100%')
    .expandSafeArea([SafeAreaType.SYSTEM, SafeAreaType.CUTOUT], [SafeAreaEdge.TOP, SafeAreaEdge.BOTTOM, SafeAreaEdge.START, SafeAreaEdge.END])
  }
}
