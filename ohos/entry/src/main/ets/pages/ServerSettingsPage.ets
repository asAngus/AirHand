import { pasteboard } from '@kit.BasicServicesKit';
import { promptAction, router } from '@kit.ArkUI';
import { AirhandController } from '../model/AirhandController';
import { ServerProfile, ServerRuntimeState } from '../model/Types';

@Entry
@Component
struct ServerSettingsPage {
  private ctl: AirhandController = AirhandController.get();
  private unsub: (() => void) | null = null;

  @State servers: ServerProfile[] = [];
  @State states: ServerRuntimeState[] = [];

  @State editingId: string | null = null;
  @State editName: string = '';
  @State editAddr: string = '';
  @State editFp: string = '';
  @State formError: string = '';

  @State showImport: boolean = false;
  @State importText: string = '';
  @State replaceMode: boolean = false;

  aboutToAppear(): void {
    this.sync();
    this.unsub = this.ctl.subscribe(() => this.sync());
  }

  aboutToDisappear(): void {
    if (this.unsub) {
      this.unsub();
      this.unsub = null;
    }
  }

  private sync(): void {
    this.servers = this.ctl.getServers();
    this.states = this.ctl.getServerStates();
  }

  private stateText(id: string): string {
    const srv = this.servers.find((s) => s.id === id);
    if (srv && !srv.enabled) return '已停用';
    const st = this.states.find((x) => x.serverId === id);
    if (!st) return '连接中';
    if (st.state === 'connected') return '在线';
    if (st.state === 'connecting') return '连接中';
    return '已断开';
  }

  private stateColor(id: string): string {
    const srv = this.servers.find((s) => s.id === id);
    if (srv && !srv.enabled) return '#6C7385';
    const st = this.states.find((x) => x.serverId === id);
    if (!st) return '#F5B84A';
    if (st.state === 'connected') return '#35D49A';
    if (st.state === 'connecting') return '#F5B84A';
    return '#FF5D6C';
  }

  private openAddForm(): void {
    this.editingId = '';
    this.editName = '';
    this.editAddr = '';
    this.editFp = '';
    this.formError = '';
  }

  private openEditForm(srv: ServerProfile): void {
    this.editingId = srv.id;
    this.editName = srv.name;
    this.editAddr = srv.address;
    this.editFp = srv.fingerprint;
    this.formError = '';
  }

  private saveForm(): void {
    const addr = this.editAddr.trim();
    if (!addr || !addr.includes(':')) {
      this.formError = '请输入有效的地址与端口（如 192.168.20.90:4433）';
      return;
    }
    const fp = this.editFp.trim();
    if (fp.length > 0) {
      const err = this.ctl.checkFingerprint(fp);
      if (err) {
        this.formError = `证书指纹格式有误：${err}`;
        return;
      }
    }

    const next: ServerProfile[] = [...this.servers];
    if (this.editingId === '') {
      next.push({
        id: `srv-${Date.now()}`,
        name: this.editName.trim(),
        address: addr,
        fingerprint: fp,
        enabled: true,
      });
    } else if (this.editingId !== null) {
      for (let i = 0; i < next.length; i++) {
        if (next[i].id === this.editingId) {
          next[i] = {
            id: next[i].id,
            name: this.editName.trim(),
            address: addr,
            fingerprint: fp,
            enabled: next[i].enabled,
          };
        }
      }
    }
    this.ctl.saveServers(next);
    this.editingId = null;
    promptAction.showToast({ message: '已保存并重新连接服务器' });
  }

  private toggleServer(id: string, on: boolean): void {
    const next: ServerProfile[] = [];
    for (let i = 0; i < this.servers.length; i++) {
      const s = this.servers[i];
      next.push({
        id: s.id,
        name: s.name,
        address: s.address,
        fingerprint: s.fingerprint,
        enabled: s.id === id ? on : s.enabled,
      });
    }
    this.ctl.saveServers(next);
  }

  private deleteServer(id: string): void {
    if (this.servers.length <= 1) {
      promptAction.showToast({ message: '至少保留一个服务器配置' });
      return;
    }
    const next = this.servers.filter((s) => s.id !== id);
    this.ctl.saveServers(next);
  }

  build() {
    Stack() {
      Column({ space: 12 }) {
        Row({ space: 10 }) {
          Button('返回')
            .height(34)
            .fontSize(13)
            .backgroundColor('#1E2433')
            .fontColor('#D5D8E2')
            .onClick(() => router.back())
          Text('中转服务器管理')
            .fontSize(18)
            .fontWeight(FontWeight.Bold)
            .fontColor('#FFFFFF')
            .layoutWeight(1)
          Button('添加')
            .height(34)
            .fontSize(13)
            .backgroundColor('#4D7CFE')
            .fontColor('#FFFFFF')
            .onClick(() => this.openAddForm())
        }
        .width('100%')
        .padding({ left: 16, right: 16, top: 14 })

        // 导入导出操作栏
        Row({ space: 10 }) {
          Button('导入配置')
            .layoutWeight(1)
            .height(36)
            .fontSize(13)
            .backgroundColor('#1E2433')
            .fontColor('#E6EAF2')
            .onClick(() => {
              this.importText = '';
              this.showImport = true;
            })

          Button('复制导出列表 (JSON)')
            .layoutWeight(1)
            .height(36)
            .fontSize(13)
            .backgroundColor('#1E2433')
            .fontColor('#E6EAF2')
            .onClick(() => {
              const exported = this.ctl.exportServers();
              const data = pasteboard.createData(pasteboard.MIMETYPE_TEXT_PLAIN, exported);
              pasteboard.getSystemPasteboard().setData(data).then(() => {
                promptAction.showToast({ message: '服务器列表 JSON 已复制到剪贴板' });
              }).catch(() => {});
            })
        }
        .width('100%')
        .padding({ left: 16, right: 16 })

        List({ space: 10 }) {
          ForEach(this.servers, (srv: ServerProfile) => {
            ListItem() {
              Column({ space: 8 }) {
                Row({ space: 10 }) {
                  Circle({ width: 8, height: 8 })
                    .fill(this.stateColor(srv.id))
                  Column({ space: 2 }) {
                    Text(srv.name || srv.address)
                      .fontSize(15)
                      .fontWeight(FontWeight.Medium)
                      .fontColor('#FFFFFF')
                    Text(`${srv.address} · ${this.stateText(srv.id)}`)
                      .fontSize(12)
                      .fontColor('#8E97AD')
                  }
                  .layoutWeight(1)
                  .alignItems(HorizontalAlign.Start)

                  Toggle({ type: ToggleType.Switch, isOn: srv.enabled })
                    .onChange((isOn: boolean) => {
                      if (isOn !== srv.enabled) {
                        this.toggleServer(srv.id, isOn);
                      }
                    })
                }
                .width('100%')

                if (srv.fingerprint.length > 0) {
                  Text(`指纹: ${srv.fingerprint.slice(0, 16)}…${srv.fingerprint.slice(-8)}`)
                    .fontSize(11)
                    .fontColor('#6C7385')
                    .width('100%')
                }

                Row({ space: 10 }) {
                  Button('编辑')
                    .height(30)
                    .fontSize(12)
                    .backgroundColor('#252C3D')
                    .fontColor('#D5D8E2')
                    .onClick(() => this.openEditForm(srv))

                  Button('删除')
                    .height(30)
                    .fontSize(12)
                    .backgroundColor('#332029')
                    .fontColor('#FF8C96')
                    .onClick(() => this.deleteServer(srv.id))
                }
              }
              .width('100%')
              .padding(14)
              .backgroundColor('#171C27')
              .borderRadius(14)
              .border({ width: 1, color: '#242B3B' })
            }
          }, (srv: ServerProfile) => srv.id)
        }
        .layoutWeight(1)
        .padding({ left: 16, right: 16, bottom: 16 })
      }
      .width('100%')
      .height('100%')
      .backgroundColor('#0F1219')

      if (this.editingId !== null) {
        Column() {
          Column({ space: 12 }) {
            Text(this.editingId === '' ? '添加中转服务器' : '编辑中转服务器')
              .fontSize(18)
              .fontWeight(FontWeight.Bold)
              .fontColor('#FFFFFF')
            TextInput({ text: this.editName, placeholder: '名称（可选，如 私有内网）' })
              .backgroundColor('#10141D')
              .fontColor('#FFFFFF')
              .placeholderColor('#6C7385')
              .height(42)
              .borderRadius(10)
              .onChange((v: string) => {
                this.editName = v;
              })
            TextInput({ text: this.editAddr, placeholder: '服务器地址（host:port，如 192.168.20.90:4433）' })
              .backgroundColor('#10141D')
              .fontColor('#FFFFFF')
              .placeholderColor('#6C7385')
              .height(42)
              .borderRadius(10)
              .onChange((v: string) => {
                this.editAddr = v;
              })
            TextInput({ text: this.editFp, placeholder: '64 位证书指纹（可选，首次连接自动信任）' })
              .backgroundColor('#10141D')
              .fontColor('#FFFFFF')
              .placeholderColor('#6C7385')
              .height(42)
              .borderRadius(10)
              .onChange((v: string) => {
                this.editFp = v;
              })
            if (this.formError.length > 0) {
              Text(this.formError).fontSize(12).fontColor('#FF7A86')
            }
            Row({ space: 10 }) {
              Button('取消')
                .layoutWeight(1)
                .backgroundColor('#262C3B')
                .fontColor('#D5D8E2')
                .onClick(() => {
                  this.editingId = null;
                })
              Button('保存')
                .layoutWeight(1)
                .backgroundColor('#4D7CFE')
                .fontColor('#FFFFFF')
                .onClick(() => this.saveForm())
            }
          }
          .width('92%')
          .padding(20)
          .backgroundColor('#161B26')
          .borderRadius(16)
          .border({ width: 1, color: '#2B3245' })
        }
        .width('100%')
        .height('100%')
        .backgroundColor('#99000000')
        .justifyContent(FlexAlign.Center)
      }

      if (this.showImport) {
        Column() {
          Column({ space: 12 }) {
            Text('导入服务器配置')
              .fontSize(18)
              .fontWeight(FontWeight.Bold)
              .fontColor('#FFFFFF')
            Text('支持桌面版导出的 JSON、config.toml（[[servers]] / [[device]]），或每行 host:port / 名称,host:port,指纹')
              .fontSize(12)
              .fontColor('#8E97AD')
            TextArea({ text: this.importText, placeholder: '粘贴配置文本…' })
              .height(140)
              .backgroundColor('#10141D')
              .fontColor('#FFFFFF')
              .placeholderColor('#6C7385')
              .borderRadius(10)
              .onChange((v: string) => {
                this.importText = v;
              })
            Row() {
              Text('替换现有全部列表')
                .fontSize(13)
                .fontColor('#D5D8E2')
              Blank()
              Toggle({ type: ToggleType.Switch, isOn: this.replaceMode })
                .onChange((on: boolean) => {
                  this.replaceMode = on;
                })
            }
            .width('100%')
            Row({ space: 10 }) {
              Button('取消')
                .layoutWeight(1)
                .backgroundColor('#262C3B')
                .fontColor('#D5D8E2')
                .onClick(() => {
                  this.showImport = false;
                })
              Button('导入')
                .layoutWeight(1)
                .backgroundColor('#4D7CFE')
                .fontColor('#FFFFFF')
                .onClick(() => {
                  try {
                    const counts = this.ctl.importConfig(this.importText, this.replaceMode);
                    if (counts.servers <= 0 && counts.devices <= 0) {
                      promptAction.showToast({ message: '未识别到有效服务器或设备条目' });
                    } else {
                      this.showImport = false;
                      promptAction.showToast({
                        message: `已导入 ${counts.servers} 台服务器、${counts.devices} 台设备`,
                      });
                    }
                  } catch (e) {
                    promptAction.showToast({ message: '配置解析失败，请检查格式' });
                  }
                })
            }
          }
          .width('92%')
          .padding(20)
          .backgroundColor('#161B26')
          .borderRadius(16)
          .border({ width: 1, color: '#2B3245' })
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
