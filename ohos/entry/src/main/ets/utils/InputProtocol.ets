import { KeyCode } from '@kit.InputKit';

export interface RemoteInputEvent {
  type: string;
  x?: number;
  y?: number;
  dx?: number;
  dy?: number;
  button?: string;
  down?: boolean;
  code?: string;
  text?: string;
  id?: number;
  phase?: string;
  action?: string;
}

export class InputBuilder {
  static mouseMove(x: number, y: number): RemoteInputEvent {
    return { type: 'mouseMove', x: clamp01(x), y: clamp01(y) };
  }

  static mouseDelta(dx: number, dy: number): RemoteInputEvent {
    return { type: 'mouseDelta', dx: Math.round(dx), dy: Math.round(dy) };
  }

  static mouseButton(button: 'left' | 'right' | 'middle' | 'back' | 'forward', down: boolean): RemoteInputEvent {
    return { type: 'mouseButton', button, down };
  }

  static wheel(dx: number, dy: number): RemoteInputEvent {
    return {
      type: 'wheel',
      dx: Math.max(-32000, Math.min(32000, Math.round(dx))),
      dy: Math.max(-32000, Math.min(32000, Math.round(dy))),
    };
  }

  static key(code: string, down: boolean): RemoteInputEvent {
    return { type: 'key', code, down };
  }

  static text(text: string): RemoteInputEvent {
    return { type: 'text', text };
  }

  static touch(id: number, phase: 'down' | 'move' | 'up' | 'cancel', x: number, y: number): RemoteInputEvent {
    return { type: 'touch', id, phase, x: clamp01(x), y: clamp01(y) };
  }

  static chord(codes: string[]): RemoteInputEvent[] {
    const out: RemoteInputEvent[] = [];
    for (const c of codes) {
      out.push(InputBuilder.key(c, true));
    }
    for (let i = codes.length - 1; i >= 0; i--) {
      out.push(InputBuilder.key(codes[i], false));
    }
    return out;
  }

  static releaseAll(): RemoteInputEvent {
    return { type: 'releaseAll' };
  }
}

function clamp01(v: number): number {
  if (v < 0) return 0;
  if (v > 1) return 1;
  return v;
}

export function mapOhosKeyCodeToW3c(keyCode: number): string | null {
  // A-Z
  if (keyCode >= KeyCode.KEYCODE_A && keyCode <= KeyCode.KEYCODE_Z) {
    const ch = String.fromCharCode('A'.charCodeAt(0) + (keyCode - KeyCode.KEYCODE_A));
    return `Key${ch}`;
  }
  // 0-9
  if (keyCode >= KeyCode.KEYCODE_0 && keyCode <= KeyCode.KEYCODE_9) {
    return `Digit${keyCode - KeyCode.KEYCODE_0}`;
  }
  // F1-F12
  if (keyCode >= KeyCode.KEYCODE_F1 && keyCode <= KeyCode.KEYCODE_F12) {
    return `F${keyCode - KeyCode.KEYCODE_F1 + 1}`;
  }
  switch (keyCode) {
    case KeyCode.KEYCODE_ENTER:
      return 'Enter';
    case KeyCode.KEYCODE_NUMPAD_ENTER:
      return 'NumpadEnter';
    case KeyCode.KEYCODE_DEL:
      return 'Backspace';
    case KeyCode.KEYCODE_FORWARD_DEL:
      return 'Delete';
    case KeyCode.KEYCODE_TAB:
      return 'Tab';
    case KeyCode.KEYCODE_GRAVE:
      return 'Backquote';
    case KeyCode.KEYCODE_ESCAPE:
      return 'Escape';
    case KeyCode.KEYCODE_SPACE:
      return 'Space';
    case KeyCode.KEYCODE_DPAD_UP:
      return 'ArrowUp';
    case KeyCode.KEYCODE_DPAD_DOWN:
      return 'ArrowDown';
    case KeyCode.KEYCODE_DPAD_LEFT:
      return 'ArrowLeft';
    case KeyCode.KEYCODE_DPAD_RIGHT:
      return 'ArrowRight';
    case KeyCode.KEYCODE_MOVE_HOME:
      return 'Home';
    case KeyCode.KEYCODE_MOVE_END:
      return 'End';
    case KeyCode.KEYCODE_PAGE_UP:
      return 'PageUp';
    case KeyCode.KEYCODE_PAGE_DOWN:
      return 'PageDown';
    case KeyCode.KEYCODE_CTRL_LEFT:
      return 'ControlLeft';
    case KeyCode.KEYCODE_CTRL_RIGHT:
      return 'ControlRight';
    case KeyCode.KEYCODE_SHIFT_LEFT:
      return 'ShiftLeft';
    case KeyCode.KEYCODE_SHIFT_RIGHT:
      return 'ShiftRight';
    case KeyCode.KEYCODE_ALT_LEFT:
      return 'AltLeft';
    case KeyCode.KEYCODE_ALT_RIGHT:
      return 'AltRight';
    case KeyCode.KEYCODE_META_LEFT:
      return 'MetaLeft';
    case KeyCode.KEYCODE_META_RIGHT:
      return 'MetaRight';
    default:
      return null;
  }
}
