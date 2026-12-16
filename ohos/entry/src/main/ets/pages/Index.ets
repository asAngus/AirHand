import { fileIo as fs } from '@kit.CoreFileKit';
import { promptAction, router } from '@kit.ArkUI';
import { ActiveSessionSnapshot, AirhandController } from '../model/AirhandController';
import { closeDrop, DROP_TYPES, openDrop } from '../utils/FileDrop';
import {
  AppSettings,
  CodeHelper,
  CodecId,
  formatProblem,
  PresetId,
  QUALITY_PRESETS,
  SavedDevice,
  ServerProfile,
  ServerRuntimeState,
} from '../model/Types';

@Entry
@Component
struct Index {
  private ctl: AirhandController = AirhandController.get();
  private unsub: (() => void) | null = null;

  @State servers: ServerProfile[] = [];
  @State serverStates: ServerRuntimeState[] = [];
  @State devices: SavedDevice[] = [];
  @State settings: AppSettings = this.ctl.getSettings();
  @State activeSession: ActiveSessionSnapshot | null = null;

  @State codeInput: string = '';
  @State pairingInput: string = '';
  @State showPairingSheet: boolean = false;
  @State pendingKind: 'desktop' | 'terminal' = 'desktop';
  @State pendingServerId: string = '';
  @State connecting: boolean = false;
  @State errorMsg: string = '';

  @State renameTarget: SavedDevice | null = null;
  @State renameInput: string = '';
  @State dropHoverKey: string = '';
  @State dropBusyKey: string = '';

  aboutToAppear(): void {
    this.syncFromController();
    this.unsub = this.ctl.subscribe(() => {
      this.syncFromController();
    });
  }

  aboutToDisappear(): void {
    this.dropHoverKey = '';
    if (this.unsub) {
      this.unsub();
      this.unsub = null;
    }
  }

  private syncFromController(): void {
    this.servers = this.ctl.getServers();
    this.serverStates = this.ctl.getServerStates();
    this.devices = this.ctl.getDevices();
    this.settings = this.ctl.getSettings();
    this.activeSession = this.ctl.getSession();

    if (this.activeSession && this.activeSession.needsPairing && this.connecting) {
      this.connecting = false;
      this.showPairingSheet = true;
      this.errorMsg = formatProblem(this.activeSession.problem);
    } else if (this.activeSession && this.activeSession.phase === 'failed' && this.connecting) {
      this.connecting = false;
      this.errorMsg = formatProblem(this.activeSession.problem);
    }
  }

  private stateColor(srvId: string): string {
    const st = this.serverStates.find((x) => x.serverId === srvId);
    if (!st) return '#6C7385';
    if (st.state === 'connected') return '#35D49A';
    if (st.state === 'connecting') return '#F5B84A';
    return '#FF5D6C';
  }

  private onlineCount(): number {
    let n = 0;
    for (let i = 0; i < this.servers.length; i++) {
      const s = this.servers[i];
      if (!s.enabled) continue;
      const st = this.serverStates.find((x) => x.serverId === s.id);
      if (st?.state === 'connected') n++;
    }
    return n;
  }

  private serverName(serverId: string): string {
    const s = this.servers.find((x) => x.id === serverId);
    if (!s) return '中转';
    return s.name || s.address;
  }

  private deviceKey(device: SavedDevice): string {
    return `${device.serverId}:${device.code}`;
  }

  private dragOverDevice(event: DragEvent, device: SavedDevice): void {
    const key = this.deviceKey(device);
    const enabled = this.dropBusyKey.length === 0;
    this.dropHoverKey = enabled ? key : '';
    event.dragBehavior = DragBehavior.COPY;
    event.setResult(enabled ? DragResult.DROP_ENABLED : DragResult.DROP_DISABLED);
  }

  private async dropOnDevice(event: DragEvent, device: SavedDevice): Promise<void> {
    const key = this.deviceKey(device);
    this.dropHoverKey = '';
    if (this.dropBusyKey.length > 0) {
      event.setResult(DragResult.DRAG_FAILED);
      promptAction.showToast({ message: '已有一批文件正在发送' });
      return;
    }
    const handles: fs.File[] = [];
    let accepted = false;
    this.dropBusyKey = key;
    try {
      const files = openDrop(event, handles);
      event.dragBehavior = DragBehavior.COPY;
      event.setResult(DragResult.DRAG_SUCCESSFUL);
      accepted = true;
      const saved = await this.ctl.dropFilesToDevice(device, files);
      if (saved) {
        promptAction.showToast({ message: `已将 ${files.length} 个文件保存到对方下载目录` });
      } else {
        promptAction.showToast({ message: '未确认全部保存，请检查对方的下载目录和 AirHand 版本' });
      }
    } catch (e) {
      if (!accepted) event.setResult(DragResult.DRAG_FAILED);
      const reason = (e as Error).message || '无法发送文件';
      promptAction.showToast({ message: `发送失败：${reason}` });
    } finally {
      closeDrop(handles);
      if (this.dropBusyKey === key) this.dropBusyKey = '';
    }
  }

  private async launchSession(
    kind: 'desktop' | 'terminal',
    codeRaw: string,
    serverId?: string,
    pairing?: string,
  ): Promise<void> {
    const clean = CodeHelper.parse(codeRaw);
    if (!clean) {
      this.errorMsg = '请输入有效的 6 位控制码';
      return;
    }
    this.errorMsg = '';
    this.connecting = true;
    this.pendingKind = kind;
    this.pendingServerId = serverId ?? '';

    const ok = await this.ctl.connectSession(kind, clean, serverId, pairing);
    this.connecting = false;
    if (ok) {
      this.showPairingSheet = false;
      this.pairingInput = '';
      const targetUrl = kind === 'desktop' ? 'pages/RemoteDesktopPage' : 'pages/TerminalPage';
      router.pushUrl({ url: targetUrl }).catch(() => {});
      return;
    }

    const sess = this.ctl.getSession();
    if (sess?.needsPairing) {
      this.showPairingSheet = true;
      this.errorMsg = formatProblem(sess.problem);
    } else if (sess?.phase === 'waitingHost') {
      promptAction.showToast({ message: '对方离线，正在等待上线…' });
    } else if (sess?.problem) {
      this.errorMsg = formatProblem(sess.problem);
    }
  }

  @Builder
  PairingOverlay() {
    Column({ space: 12 }) {
      Text('需要配对验证')
        .fontSize(18)
        .fontWeight(FontWeight.Bold)
        .fontColor('#FFFFFF')
      Text(this.errorMsg || '请输入被控端屏幕上显示的临时或固定配对码')
        .fontSize(13)
        .fontColor('#A3ACC2')
      TextInput({ text: this.pairingInput, placeholder: '输入配对码' })
        .backgroundColor('#1B202C')
        .fontColor('#FFFFFF')
        .placeholderColor('#6C7385')
        .borderRadius(10)
        .height(44)
        .onChange((val: string) => {
          this.pairingInput = val;
        })
      Row({ space: 12 }) {
        Button('取消')
          .layoutWeight(1)
          .backgroundColor('#262C3B')
          .fontColor('#D5D8E2')
          .onClick(() => {
            this.showPairingSheet = false;
            this.pairingInput = '';
          })
        Button('确认连接')
          .layoutWeight(1)
          .backgroundColor('#4D7CFE')
          .fontColor('#FFFFFF')
          .onClick(() => {
            this.launchSession(this.pendingKind, this.codeInput, this.pendingServerId || undefined, this.pairingInput.trim());
          })
      }
      .width('100%')
    }
    .width('90%')
    .padding(20)
    .backgroundColor('#161B26')
    .borderRadius(16)
    .border({ width: 1, color: '#2B3245' })
  }

  @Builder
  RenameOverlay() {
    Column({ space: 12 }) {
      Text('重命名设备')
        .fontSize(18)
        .fontWeight(FontWeight.Bold)
        .fontColor('#FFFFFF')
      TextInput({ text: this.renameInput, placeholder: '设备备注名称' })
        .backgroundColor('#1B202C')
        .fontColor('#FFFFFF')
        .placeholderColor('#6C7385')
        .borderRadius(10)
        .height(44)
        .onChange((val: string) => {
          this.renameInput = val;
        })
      Row({ space: 12 }) {
        Button('取消')
          .layoutWeight(1)
          .backgroundColor('#262C3B')
          .fontColor('#D5D8E2')
          .onClick(() => {
            this.renameTarget = null;
          })
        Button('保存')
          .layoutWeight(1)
          .backgroundColor('#4D7CFE')
          .fontColor('#FFFFFF')
          .onClick(() => {
            if (this.renameTarget) {
              this.ctl.renameDevice(this.renameTarget.code, this.renameTarget.serverId, this.renameInput);
            }
            this.renameTarget = null;
          })
      }
      .width('100%')
    }
    .width('90%')
    .padding(20)
    .backgroundColor('#161B26')
    .borderRadius(16)
    .border({ width: 1, color: '#2B3245' })
  }

  build() {
    Stack() {
      Column({ space: 14 }) {
        // 顶部栏
        Row() {
          Column({ space: 2 }) {
            Text('Airhand 鸿蒙控制端')
              .fontSize(22)
              .fontWeight(FontWeight.Bold)
              .fontColor('#FFFFFF')
            Text(`中转服务器：${this.onlineCount()}/${this.servers.filter((s) => s.enabled).length} 在线`)
              .fontSize(12)
              .fontColor('#8E97AD')
          }
          .alignItems(HorizontalAlign.Start)
          Blank()
          Button('服务器设置')
            .height(34)
            .fontSize(13)
            .backgroundColor('#1E2433')
            .fontColor('#D5D8E2')
            .borderRadius(10)
            .onClick(() => {
              router.pushUrl({ url: 'pages/ServerSettingsPage' }).catch(() => {});
            })
        }
        .width('100%')
        .padding({ left: 16, right: 16, top: 14 })

        // 多服务端状态胶囊
        Scroll() {
          Row({ space: 8 }) {
            ForEach(this.servers, (srv: ServerProfile) => {
              Row({ space: 6 }) {
                Circle({ width: 8, height: 8 })
                  .fill(this.stateColor(srv.id))
                Text(srv.name || srv.address)
                  .fontSize(12)
                  .fontColor(srv.enabled ? '#E6EAF2' : '#6C7385')
              }
              .padding({ left: 10, right: 10, top: 6, bottom: 6 })
              .backgroundColor('#171C27')
              .borderRadius(14)
              .border({ width: 1, color: '#262E40' })
            }, (srv: ServerProfile) => srv.id)
          }
          .padding({ left: 16, right: 16 })
        }
        .scrollable(ScrollDirection.Horizontal)
        .scrollBar(BarState.Off)
        .width('100%')

        // 连接卡片
        Column({ space: 12 }) {
          Text('远程连接')
            .fontSize(15)
            .fontWeight(FontWeight.Medium)
            .fontColor('#E6EAF2')
            .alignSelf(ItemAlign.Start)

          TextInput({ text: this.codeInput, placeholder: '输入 6 位设备控制码（如 123 456）' })
            .type(InputType.Number)
            .maxLength(9)
            .height(48)
            .fontSize(18)
            .fontColor('#FFFFFF')
            .placeholderColor('#6C7385')
            .backgroundColor('#10141D')
            .borderRadius(12)
            .padding({ left: 14, right: 14 })
            .onChange((val: string) => {
              this.codeInput = val;
              this.errorMsg = '';
            })

          Row({ space: 10 }) {
            Button(this.connecting && this.pendingKind === 'desktop' ? '连接中…' : '控制桌面')
              .layoutWeight(1)
              .height(44)
              .fontSize(15)
              .fontWeight(FontWeight.Medium)
              .backgroundColor('#4D7CFE')
              .fontColor('#FFFFFF')
              .borderRadius(12)
              .enabled(!this.connecting)
              .onClick(() => {
                this.launchSession('desktop', this.codeInput);
              })

            Button(this.connecting && this.pendingKind === 'terminal' ? '连接中…' : '远程终端')
              .layoutWeight(1)
              .height(44)
              .fontSize(15)
              .fontWeight(FontWeight.Medium)
              .backgroundColor('#222A3A')
              .fontColor('#E6EAF2')
              .borderRadius(12)
              .enabled(!this.connecting)
              .onClick(() => {
                this.launchSession('terminal', this.codeInput);
              })
          }
          .width('100%')

          if (this.errorMsg.length > 0) {
            Text(this.errorMsg)
              .fontSize(12)
              .fontColor('#FF7A86')
              .width('100%')
          }

          // 默认连接偏好快捷栏
          Row({ space: 8 }) {
            Button(`画质: ${QUALITY_PRESETS.find((p) => p.id === this.settings.preset)?.label ?? '均衡'}`)
              .height(30)
              .fontSize(11)
              .backgroundColor('#1F2533')
              .fontColor('#C6CDE0')
              .borderRadius(8)
              .onClick(() => {
                const idx = QUALITY_PRESETS.findIndex((p) => p.id === this.settings.preset);
                const next = QUALITY_PRESETS[(idx + 1) % QUALITY_PRESETS.length].id as PresetId;
                const s = this.ctl.getSettings();
                s.preset = next;
                this.ctl.updateSettings(s);
              })

            Button(`编码: ${this.settings.codec.toUpperCase()}`)
              .height(30)
              .fontSize(11)
              .backgroundColor('#1F2533')
              .fontColor('#C6CDE0')
              .borderRadius(8)
              .onClick(() => {
                const codecs: CodecId[] = ['h264', 'h265', 'av1'];
                const next = codecs[(codecs.indexOf(this.settings.codec) + 1) % codecs.length];
                const s = this.ctl.getSettings();
                s.codec = next;
                this.ctl.updateSettings(s);
              })

            Button(this.settings.audio ? '声音: 开' : '声音: 关')
              .height(30)
              .fontSize(11)
              .backgroundColor(this.settings.audio ? '#1F3A33' : '#1F2533')
              .fontColor(this.settings.audio ? '#5EE3B0' : '#9AA4BA')
              .borderRadius(8)
              .onClick(() => {
                const s = this.ctl.getSettings();
                s.audio = !s.audio;
                this.ctl.updateSettings(s);
              })

            Button(this.settings.privacy ? '隐私屏: 开' : '隐私屏: 关')
              .height(30)
              .fontSize(11)
              .backgroundColor(this.settings.privacy ? '#283152' : '#1F2533')
              .fontColor(this.settings.privacy ? '#9AAEFF' : '#9AA4BA')
              .borderRadius(8)
              .onClick(() => {
                const s = this.ctl.getSettings();
                s.privacy = !s.privacy;
                this.ctl.updateSettings(s);
              })
          }
          .width('100%')
        }
        .padding(16)
        .margin({ left: 16, right: 16 })
        .backgroundColor('#171C27')
        .borderRadius(16)
        .border({ width: 1, color: '#242B3B' })

        // 最近设备列表
        Row() {
          Text('最近设备')
            .fontSize(15)
            .fontWeight(FontWeight.Medium)
            .fontColor('#E6EAF2')
          Blank()
          Text(`${this.devices.length} 台`)
            .fontSize(12)
            .fontColor('#7D869C')
        }
        .width('100%')
        .padding({ left: 18, right: 18 })

        if (this.devices.length === 0) {
          Column({ space: 6 }) {
            Text('暂无已保存设备')
              .fontSize(14)
              .fontColor('#8E97AD')
            Text('首次输入控制码连接成功后会自动保存在这里，支持一键续连')
              .fontSize(12)
              .fontColor('#5F677A')
          }
          .width('100%')
          .padding(32)
          .alignItems(HorizontalAlign.Center)
        } else {
          List({ space: 10 }) {
            ForEach(this.devices, (dev: SavedDevice) => {
              ListItem() {
                Row({ space: 12 }) {
                  Column({ space: 4 }) {
                    Row({ space: 8 }) {
                      Text(dev.name || CodeHelper.format(dev.code))
                        .fontSize(15)
                        .fontWeight(FontWeight.Medium)
                        .fontColor('#FFFFFF')
                        .maxLines(1)
                        .textOverflow({ overflow: TextOverflow.Ellipsis })
                      Text(this.serverName(dev.serverId))
                        .fontSize(11)
                        .fontColor('#9AAEFF')
                        .backgroundColor('#212A42')
                        .padding({ left: 6, right: 6, top: 2, bottom: 2 })
                        .borderRadius(6)
                    }
                    Text(`${CodeHelper.format(dev.code)}${dev.hostOs ? ` · ${dev.hostOs}` : ''}`)
                      .fontSize(12)
                      .fontColor('#8E97AD')
                    if (this.dropBusyKey === this.deviceKey(dev)) {
                      Text('正在发送到对方下载目录…')
                        .fontSize(11)
                        .fontColor('#5EE3B0')
                    } else if (this.dropHoverKey === this.deviceKey(dev)) {
                      Text('松开后复制到对方下载目录')
                        .fontSize(11)
                        .fontColor('#9AAEFF')
                    }
                  }
                  .layoutWeight(1)
                  .alignItems(HorizontalAlign.Start)

                  Button('桌面')
                    .height(32)
                    .fontSize(12)
                    .backgroundColor('#4D7CFE')
                    .fontColor('#FFFFFF')
                    .borderRadius(8)
                    .onClick(() => {
                      this.codeInput = dev.code;
                      this.launchSession('desktop', dev.code, dev.serverId);
                    })

                  Button('终端')
                    .height(32)
                    .fontSize(12)
                    .backgroundColor('#252D3D')
                    .fontColor('#E6EAF2')
                    .borderRadius(8)
                    .onClick(() => {
                      this.codeInput = dev.code;
                      this.launchSession('terminal', dev.code, dev.serverId);
                    })
                }
                .width('100%')
                .padding(14)
                .backgroundColor(this.dropHoverKey === this.deviceKey(dev) ? '#202A43' : '#171C27')
                .borderRadius(14)
                .border({
                  width: this.dropHoverKey === this.deviceKey(dev) ? 2 : 1,
                  color: this.dropBusyKey === this.deviceKey(dev)
                    ? '#35D49A'
                    : (this.dropHoverKey === this.deviceKey(dev) ? '#668DFF' : '#242B3B'),
                })
                .allowDrop(DROP_TYPES)
                .onDragEnter((event: DragEvent) => this.dragOverDevice(event, dev))
                .onDragMove((event: DragEvent) => this.dragOverDevice(event, dev))
                .onDragLeave(() => {
                  if (this.dropHoverKey === this.deviceKey(dev)) this.dropHoverKey = '';
                })
                .onDrop((event: DragEvent) => { this.dropOnDevice(event, dev); })
                .gesture(
                  LongPressGesture().onAction(() => {
                    ActionSheet.show({
                      title: dev.name || dev.code,
                      message: `控制码 ${CodeHelper.format(dev.code)}`,
                      autoCancel: true,
                      sheets: [
                        {
                          title: '重命名',
                          action: () => {
                            this.renameTarget = dev;
                            this.renameInput = dev.name;
                          },
                        },
                        {
                          title: '移除设备',
                          action: () => {
                            this.ctl.removeDevice(dev.code, dev.serverId);
                          },
                        },
                      ],
                    });
                  }),
                )
              }
            }, (dev: SavedDevice) => `${dev.serverId}:${dev.code}`)
          }
          .layoutWeight(1)
          .padding({ left: 16, right: 16, bottom: 16 })
        }
      }
      .width('100%')
      .height('100%')
      .backgroundColor('#0F1219')

      if (this.showPairingSheet) {
        Column() {
          this.PairingOverlay()
        }
        .width('100%')
        .height('100%')
        .backgroundColor('#99000000')
        .justifyContent(FlexAlign.Center)
      }

      if (this.renameTarget !== null) {
        Column() {
          this.RenameOverlay()
        }
        .width('100%')
        .height('100%')
        .backgroundColor('#99000000')
        .justifyContent(FlexAlign.Center)
      }
    }
    .width('100%')
    .height('100%')
  }
}
