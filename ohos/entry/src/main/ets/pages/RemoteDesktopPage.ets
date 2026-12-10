import { pasteboard } from '@kit.BasicServicesKit';
import { promptAction, router } from '@kit.ArkUI';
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

@Entry
@Component
struct RemoteDesktopPage {
  private ctl: AirhandController = AirhandController.get();
  private xController: XComponentController = new XComponentController();
  private unsub: (() => void) | null = null;

  @State session: ActiveSessionSnapshot | null = null;
  @State viewWidth: number = 1;
  @State viewHeight: number = 1;

  @State toolbarOpen: boolean = true;
  @State showInputSheet: boolean = false;
  @State textToSend: string = '';

  // 触控手势跟踪
  private activeTouchCount: number = 0;
  private touchMoved: boolean = false;
  private downX: number = 0;
  private downY: number = 0;
  private lastX: number = 0;
  private lastY: number = 0;
  private twoFingerDownTime: number = 0;
  private draggingLeft: boolean = false;

  aboutToAppear(): void {
    this.session = this.ctl.getSession();
    this.unsub = this.ctl.subscribe(() => {
      this.session = this.ctl.getSession();
    });
  }

  aboutToDisappear(): void {
    if (this.unsub) {
      this.unsub();
      this.unsub = null;
    }
    this.ctl.detachSurface();
  }

  private computeVideoFrameRect(): { left: number; top: number; w: number; h: number } {
    const vw = Math.max(1, this.viewWidth);
    const vh = Math.max(1, this.viewHeight);
    const rw = this.session?.videoWidth ?? 0;
    const rh = this.session?.videoHeight ?? 0;
    if (rw <= 0 || rh <= 0) {
      return { left: 0, top: 0, w: vw, h: vh };
    }
    const videoRatio = rw / rh;
    const viewRatio = vw / vh;
    if (videoRatio > viewRatio) {
      const h = vw / videoRatio;
      return { left: 0, top: (vh - h) / 2, w: vw, h };
    } else {
      const w = vh * videoRatio;
      return { left: (vw - w) / 2, top: 0, w, h: vh };
    }
  }

  private toNormalized(px: number, py: number): { x: number; y: number } {
    const r = this.computeVideoFrameRect();
    return {
      x: Math.max(0, Math.min(1, (px - r.left) / Math.max(1, r.w))),
      y: Math.max(0, Math.min(1, (py - r.top) / Math.max(1, r.h))),
    };
  }

  private handleTouchEvent(event: TouchEvent): void {
    const sess = this.session;
    if (!sess || sess.phase !== 'live') return;
    const touches = event.touches;
    if (!touches || touches.length === 0) return;

    const primary = touches[0];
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

    // 2. 直触鼠标点按模式
    if (mode === 'direct' && !sess.mouseLocked) {
      const norm = this.toNormalized(primary.x, primary.y);
      if (event.type === TouchType.Down && touches.length === 1) {
        this.ctl.moveLocalCursor(norm.x, norm.y);
        this.ctl.sendInput([
          InputBuilder.mouseMove(norm.x, norm.y),
          InputBuilder.mouseButton('left', true),
        ]);
      } else if (event.type === TouchType.Move && touches.length === 1) {
        this.ctl.moveLocalCursor(norm.x, norm.y);
        this.ctl.sendInput([InputBuilder.mouseMove(norm.x, norm.y)]);
      } else if (event.type === TouchType.Up || event.type === TouchType.Cancel) {
        this.ctl.sendInput([InputBuilder.mouseButton('left', false)]);
      }
      return;
    }

    // 3. 触控板模式（相对移动 / 光标锁定）
    if (event.type === TouchType.Down) {
      this.activeTouchCount = touches.length;
      if (touches.length === 1) {
        this.downX = primary.x;
        this.downY = primary.y;
        this.lastX = primary.x;
        this.lastY = primary.y;
        this.touchMoved = false;
      } else if (touches.length === 2) {
        this.twoFingerDownTime = Date.now();
        this.lastX = primary.x;
        this.lastY = primary.y;
        this.touchMoved = false;
      }
    } else if (event.type === TouchType.Move) {
      const dx = primary.x - this.lastX;
      const dy = primary.y - this.lastY;
      this.lastX = primary.x;
      this.lastY = primary.y;

      if (Math.abs(primary.x - this.downX) > 8 || Math.abs(primary.y - this.downY) > 8) {
        this.touchMoved = true;
      }

      if (touches.length >= 2) {
        // 双指滑动滚轮
        if (Math.abs(dx) > 0.5 || Math.abs(dy) > 0.5) {
          this.ctl.sendInput([InputBuilder.wheel(dx * 6, dy * 6)]);
        }
      } else if (touches.length === 1) {
        if (sess.mouseLocked) {
          this.ctl.sendInput([InputBuilder.mouseDelta(dx * 2, dy * 2)]);
        } else {
          const r = this.computeVideoFrameRect();
          const nextX = sess.cursorX + dx / Math.max(1, r.w);
          const nextY = sess.cursorY + dy / Math.max(1, r.h);
          this.ctl.moveLocalCursor(nextX, nextY);
          this.ctl.sendInput([InputBuilder.mouseMove(sess.cursorX, sess.cursorY)]);
        }
      }
    } else if (event.type === TouchType.Up || event.type === TouchType.Cancel) {
      if (this.draggingLeft) {
        this.draggingLeft = false;
        this.ctl.sendInput([InputBuilder.mouseButton('left', false)]);
      } else if (!this.touchMoved) {
        if (this.activeTouchCount >= 2 && Date.now() - this.twoFingerDownTime < 350) {
          // 双指轻点 -> 右键
          this.ctl.sendInput([
            InputBuilder.mouseButton('right', true),
            InputBuilder.mouseButton('right', false),
          ]);
        } else if (this.activeTouchCount === 1 && event.type === TouchType.Up) {
          // 单指轻点 -> 左键
          this.ctl.sendInput([
            InputBuilder.mouseButton('left', true),
            InputBuilder.mouseButton('left', false),
          ]);
        }
      }
      if (touches.length <= 1) {
        this.activeTouchCount = 0;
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

  private pastePhoneClipboard(): void {
    pasteboard.getSystemPasteboard().getData().then((data: pasteboard.PasteData) => {
      const txt = data.getPrimaryText();
      if (txt && txt.length > 0) {
        this.ctl.sendClipboardText(txt);
        this.ctl.sendInput([InputBuilder.text(txt)]);
        promptAction.showToast({ message: '已发送手机剪贴板内容' });
      }
    }).catch(() => {
      promptAction.showToast({ message: '读取剪贴板失败或为空' });
    });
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
            const sid = this.xController.getXComponentSurfaceId();
            this.ctl.attachSurface(sid);
          })
          .onDestroy(() => {
            this.ctl.detachSurface();
          })
          .width(this.computeVideoFrameRect().w)
          .height(this.computeVideoFrameRect().h)
          .position({
            x: this.computeVideoFrameRect().left,
            y: this.computeVideoFrameRect().top,
          })

        // 触控板模式下的本地虚拟指针
        if (this.session && this.session.mouseMode === 'touchpad' && this.session.cursorVisible && !this.session.cursorInFrame) {
          Circle({ width: 12, height: 12 })
            .fill('#CCFFFFFF')
            .stroke('#0F1219')
            .strokeWidth(2)
            .position({
              x: this.computeVideoFrameRect().left + this.session.cursorX * this.computeVideoFrameRect().w - 6,
              y: this.computeVideoFrameRect().top + this.session.cursorY * this.computeVideoFrameRect().h - 6,
            })
            .hitTestBehavior(HitTestMode.None)
        }
      }
      .width('100%')
      .height('100%')
      .backgroundColor('#000000')
      .onAreaChange((_oldVal: Area, newVal: Area) => {
        this.viewWidth = Number(newVal.width);
        this.viewHeight = Number(newVal.height);
      })
      .onTouch((ev: TouchEvent) => this.handleTouchEvent(ev))
      .onKeyEvent((ev: KeyEvent) => {
        const w3c = mapOhosKeyCodeToW3c(ev.keyCode);
        if (w3c) {
          this.ctl.sendInput([InputBuilder.key(w3c, ev.type === KeyType.Down)]);
        }
      })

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

      // 顶部悬浮状态 + 折叠开关
      Row({ space: 8 }) {
        Button(this.toolbarOpen ? '收起菜单' : '控制菜单')
          .height(30)
          .fontSize(12)
          .backgroundColor('#CC1B2230')
          .fontColor('#FFFFFF')
          .borderRadius(15)
          .onClick(() => {
            this.toolbarOpen = !this.toolbarOpen;
          })

        if (this.session?.stats) {
          Text(`${Math.round(this.session.stats.fps)}fps · ${Math.round(this.session.stats.kbps)}kbps · ${this.session.stats.direct ? '直连' : '中转'}`)
            .fontSize(11)
            .fontColor('#D5D8E2')
            .padding({ left: 10, right: 10, top: 6, bottom: 6 })
            .backgroundColor('#AA111622')
            .borderRadius(12)
        }

        if (this.session?.clipboardOffer) {
          Button(`收到 ${this.session.clipboardOffer.items.length} 个文件`)
            .height(30)
            .fontSize(11)
            .backgroundColor('#35D49A')
            .fontColor('#0F1219')
            .borderRadius(14)
            .onClick(() => {
              router.pushUrl({ url: 'pages/FileTransferPage' }).catch(() => {});
            })
        }
      }
      .padding({ left: 12, top: 10 })

      // 底部操作栏
      if (this.toolbarOpen && this.session) {
        Column({ space: 8 }) {
          Scroll() {
            Row({ space: 8 }) {
              Button('断开')
                .height(32)
                .fontSize(12)
                .backgroundColor('#B8323E')
                .fontColor('#FFFFFF')
                .onClick(() => {
                  this.ctl.disconnectSession();
                  router.back();
                })

              Button(this.session.mouseMode === 'touchpad' ? '模式:触控板' : this.session.mouseMode === 'direct' ? '模式:直触' : '模式:触屏')
                .height(32)
                .fontSize(12)
                .backgroundColor('#222A3A')
                .fontColor('#FFFFFF')
                .onClick(() => {
                  const order: MouseMode[] = ['touchpad', 'direct', 'touch'];
                  const cur = this.session?.mouseMode ?? 'touchpad';
                  const next = order[(order.indexOf(cur) + 1) % order.length];
                  this.ctl.setMouseMode(next);
                })

              Button('输文字')
                .height(32)
                .fontSize(12)
                .backgroundColor('#222A3A')
                .fontColor('#FFFFFF')
                .onClick(() => {
                  this.showInputSheet = true;
                })

              Button('画质')
                .height(32)
                .fontSize(12)
                .backgroundColor('#222A3A')
                .fontColor('#FFFFFF')
                .onClick(() => this.cyclePreset())

              Button('编码')
                .height(32)
                .fontSize(12)
                .backgroundColor('#222A3A')
                .fontColor('#FFFFFF')
                .onClick(() => this.cycleCodec())

              if (this.session.hello && this.session.hello.displays.length > 1) {
                Button(`切屏(${this.session.hello.current + 1}/${this.session.hello.displays.length})`)
                  .height(32)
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
                .height(32)
                .fontSize(12)
                .backgroundColor(this.session.audioEnabled ? '#1E4638' : '#222A3A')
                .fontColor('#FFFFFF')
                .onClick(() => this.ctl.toggleAudio(!(this.session?.audioEnabled ?? false)))

              if (this.session.privacyState && this.session.privacyState !== 'unavailable' && this.session.privacyState !== 'notAllowed') {
                Button(this.session.privacyWanted ? '隐私屏开' : '隐私屏关')
                  .height(32)
                  .fontSize(12)
                  .backgroundColor(this.session.privacyWanted ? '#2E4380' : '#222A3A')
                  .fontColor('#FFFFFF')
                  .onClick(() => this.ctl.togglePrivacy(!(this.session?.privacyWanted ?? false)))
              }

              Button('传文件')
                .height(32)
                .fontSize(12)
                .backgroundColor('#222A3A')
                .fontColor('#FFFFFF')
                .onClick(() => {
                  router.pushUrl({ url: 'pages/FileTransferPage' }).catch(() => {});
                })

              Button('粘贴剪贴板')
                .height(32)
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
              Button('Esc').height(28).fontSize(11).backgroundColor('#1A202C').fontColor('#E6EAF2')
                .onClick(() => this.ctl.sendInput(InputBuilder.chord(['Escape'])))
              Button('Tab').height(28).fontSize(11).backgroundColor('#1A202C').fontColor('#E6EAF2')
                .onClick(() => this.ctl.sendInput(InputBuilder.chord(['Tab'])))
              Button('回车').height(28).fontSize(11).backgroundColor('#1A202C').fontColor('#E6EAF2')
                .onClick(() => this.ctl.sendInput(InputBuilder.chord(['Enter'])))
              Button('退格').height(28).fontSize(11).backgroundColor('#1A202C').fontColor('#E6EAF2')
                .onClick(() => this.ctl.sendInput(InputBuilder.chord(['Backspace'])))
              Button('Ctrl+C').height(28).fontSize(11).backgroundColor('#1A202C').fontColor('#E6EAF2')
                .onClick(() => this.ctl.sendInput(InputBuilder.chord(['ControlLeft', 'KeyC'])))
              Button('Ctrl+V').height(28).fontSize(11).backgroundColor('#1A202C').fontColor('#E6EAF2')
                .onClick(() => this.ctl.sendInput(InputBuilder.chord(['ControlLeft', 'KeyV'])))
              Button('Win/Cmd').height(28).fontSize(11).backgroundColor('#1A202C').fontColor('#E6EAF2')
                .onClick(() => this.ctl.sendInput(InputBuilder.chord(['MetaLeft'])))
              Button('Ctrl+Alt+Del').height(28).fontSize(11).backgroundColor('#38232A').fontColor('#FF9AA2')
                .onClick(() => this.ctl.sendInput(InputBuilder.chord(['ControlLeft', 'AltLeft', 'Delete'])))
            }
          }
          .scrollable(ScrollDirection.Horizontal)
          .scrollBar(BarState.Off)
        }
        .width('96%')
        .padding(10)
        .backgroundColor('#D9131824')
        .borderRadius(14)
        .position({ x: '2%', y: Math.max(60, this.viewHeight - 102) })
      }

      if (this.showInputSheet) {
        Column() {
          Column({ space: 12 }) {
            Text('发送文本到远端')
              .fontSize(16)
              .fontWeight(FontWeight.Bold)
              .fontColor('#FFFFFF')
            TextInput({ text: this.textToSend, placeholder: '支持中文、英文或命令文本…' })
              .backgroundColor('#10141D')
              .fontColor('#FFFFFF')
              .placeholderColor('#6C7385')
              .height(44)
              .borderRadius(10)
              .onChange((v: string) => {
                this.textToSend = v;
              })
            Row({ space: 10 }) {
              Button('取消')
                .layoutWeight(1)
                .backgroundColor('#262C3B')
                .fontColor('#D5D8E2')
                .onClick(() => {
                  this.showInputSheet = false;
                })
              Button('发送')
                .layoutWeight(1)
                .backgroundColor('#4D7CFE')
                .fontColor('#FFFFFF')
                .onClick(() => {
                  if (this.textToSend.length > 0) {
                    this.ctl.sendInput([InputBuilder.text(this.textToSend)]);
                    this.textToSend = '';
                  }
                  this.showInputSheet = false;
                })
            }
          }
          .width('86%')
          .padding(18)
          .backgroundColor('#161B26')
          .borderRadius(16)
          .border({ width: 1, color: '#2B3245' })
        }
        .width('100%')
        .height('100%')
        .backgroundColor('#88000000')
        .justifyContent(FlexAlign.Center)
      }
    }
    .width('100%')
    .height('100%')
  }
}
