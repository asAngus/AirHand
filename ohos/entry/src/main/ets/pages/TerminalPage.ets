import { pasteboard } from '@kit.BasicServicesKit';
import { promptAction, router } from '@kit.ArkUI';
import { webview } from '@kit.ArkWeb';
import { ActiveSessionSnapshot, AirhandController } from '../model/AirhandController';
import { formatProblem } from '../model/Types';

interface WebBridgeMsg {
  t: string;
  cols?: number;
  rows?: number;
  measured?: boolean;
  d?: string;
  term?: number;
  offset?: number;
  size?: number;
}

class TerminalJsBridge {
  private onMessage: (json: string) => void;

  constructor(onMessage: (json: string) => void) {
    this.onMessage = onMessage;
  }

  post(json: string): void {
    this.onMessage(json);
  }
}

@Entry
@Component
struct TerminalPage {
  private ctl: AirhandController = AirhandController.get();
  private webController: webview.WebviewController = new webview.WebviewController();
  private unsub: (() => void) | null = null;
  private webReady: boolean = false;
  private pendingScripts: string[] = [];

  @State session: ActiveSessionSnapshot | null = null;
  @State termStatus: string = '正在打开远程终端…';
  @State textInput: string = '';
  @State showSoftBar: boolean = true;

  private jsBridge: TerminalJsBridge = new TerminalJsBridge((json: string) => {
    this.handleWebMessage(json);
  });

  aboutToAppear(): void {
    this.session = this.ctl.getSession();
    this.unsub = this.ctl.subscribe(() => {
      this.session = this.ctl.getSession();
    });
    this.ctl.setTerminalListener({
      onOpened: (term: number, offset: number, resumed: boolean) => {
        this.termStatus = resumed ? '已接回远程终端' : '终端已就绪';
        this.callTerminalJs(`window.airhand && window.airhand.begin(${term}, ${offset})`);
      },
      onOutput: (term: number, data: string, bytes: number) => {
        this.callTerminalJs(`window.airhand && window.airhand.write(${JSON.stringify(data)}, ${bytes}, ${term})`);
      },
      onNote: (text: string) => {
        this.callTerminalJs(`window.airhand && window.airhand.note(${JSON.stringify(text)})`);
      },
      onExited: (_term: number, exitCode: number | undefined) => {
        this.termStatus = exitCode !== undefined ? `进程已退出 (${exitCode})` : '终端已退出';
        this.callTerminalJs(`window.airhand && window.airhand.note(${JSON.stringify(this.termStatus)})`);
      },
      onFailed: (error: string) => {
        this.termStatus = error;
        this.callTerminalJs(`window.airhand && window.airhand.note(${JSON.stringify(error)})`);
      },
      onWindowsMode: (isWin: boolean) => {
        this.callTerminalJs(`window.airhand && window.airhand.windows(${isWin ? 'true' : 'false'})`);
      },
    });
  }

  aboutToDisappear(): void {
    if (this.unsub) {
      this.unsub();
      this.unsub = null;
    }
    this.ctl.setTerminalListener(null);
    this.ctl.closeRemoteTerminal();
    this.ctl.disconnectSession();
  }

  private callTerminalJs(js: string): void {
    if (!this.webReady) {
      this.pendingScripts.push(js);
      return;
    }
    this.webController.runJavaScript(js).catch(() => {});
  }

  private handleWebMessage(raw: string): void {
    let m: WebBridgeMsg;
    try {
      m = JSON.parse(raw) as WebBridgeMsg;
    } catch (e) {
      return;
    }
    switch (m.t) {
      case 'ready': {
        this.webReady = true;
        if (m.cols && m.rows) {
          this.ctl.resizeRemoteTerminal(m.cols, m.rows);
        }
        for (let i = 0; i < this.pendingScripts.length; i++) {
          this.webController.runJavaScript(this.pendingScripts[i]).catch(() => {});
        }
        this.pendingScripts = [];
        break;
      }
      case 'data': {
        if (m.d) {
          this.ctl.sendTerminalInput(m.d);
        }
        break;
      }
      case 'size': {
        if (m.cols && m.rows) {
          this.ctl.resizeRemoteTerminal(m.cols, m.rows);
        }
        break;
      }
      case 'ack': {
        if (m.term !== undefined && m.offset !== undefined) {
          this.ctl.ackRemoteTerminal(m.term, m.offset);
        }
        break;
      }
      case 'font': {
        if (m.size) {
          const s = this.ctl.getSettings();
          s.terminalFont = m.size;
          this.ctl.updateSettings(s);
        }
        break;
      }
      case 'longPress': {
        this.copyTerminalText();
        break;
      }
      default:
        break;
    }
  }

  private copyTerminalText(): void {
    this.webController.runJavaScript('window.airhand ? window.airhand.copyText(2000) : ""').then((res: string) => {
      let text = res;
      try {
        text = JSON.parse(res) as string;
      } catch (e) {
      }
      if (text && text.length > 0) {
        const data = pasteboard.createData(pasteboard.MIMETYPE_TEXT_PLAIN, text);
        pasteboard.getSystemPasteboard().setData(data).then(() => {
          promptAction.showToast({ message: '已复制终端内容' });
        }).catch(() => {});
      }
    }).catch(() => {});
  }

  private pasteToTerminal(): void {
    pasteboard.getSystemPasteboard().getData().then((data: pasteboard.PasteData) => {
      const txt = data.getPrimaryText();
      if (txt) {
        this.callTerminalJs(`window.airhand && window.airhand.paste(${JSON.stringify(txt)})`);
      }
    }).catch(() => {});
  }

  build() {
    Column() {
      // 顶部状态栏
      Row({ space: 8 }) {
        Button('返回')
          .height(32)
          .fontSize(12)
          .backgroundColor('#1E2433')
          .fontColor('#D5D8E2')
          .onClick(() => router.back())

        Column({ space: 1 }) {
          Text(this.session?.hostName || '远程终端')
            .fontSize(15)
            .fontWeight(FontWeight.Medium)
            .fontColor('#FFFFFF')
            .maxLines(1)
          Text(
            this.session && this.session.phase !== 'live'
              ? formatProblem(this.session.problem)
              : this.termStatus,
          )
            .fontSize(11)
            .fontColor('#8E97AD')
            .maxLines(1)
        }
        .layoutWeight(1)
        .alignItems(HorizontalAlign.Start)

        Button('新建')
          .height(30)
          .fontSize(12)
          .backgroundColor('#222A3A')
          .fontColor('#E6EAF2')
          .onClick(() => {
            this.callTerminalJs('window.airhand && window.airhand.reset()');
            this.ctl.openRemoteTerminal(true);
          })

        Button('粘贴')
          .height(30)
          .fontSize(12)
          .backgroundColor('#222A3A')
          .fontColor('#E6EAF2')
          .onClick(() => this.pasteToTerminal())

        Button('复制')
          .height(30)
          .fontSize(12)
          .backgroundColor('#222A3A')
          .fontColor('#E6EAF2')
          .onClick(() => this.copyTerminalText())
      }
      .width('100%')
      .padding({ left: 12, right: 12, top: 8, bottom: 8 })
      .backgroundColor('#141822')

      // ArkWeb 加载 xterm.js 终端页
      Web({
        src: $rawfile(`terminal/index.html?font=${this.ctl.getSettings().terminalFont}`),
        controller: this.webController,
      })
        .javaScriptAccess(true)
        .domStorageAccess(false)
        .fileAccess(false)
        .backgroundColor('#0B0D14')
        .javaScriptProxy({
          object: this.jsBridge,
          name: 'AirhandOhos',
          methodList: ['post'],
          controller: this.webController,
        })
        .layoutWeight(1)
        .width('100%')

      // 快捷按键栏与命令输入框
      if (this.showSoftBar) {
        Column({ space: 6 }) {
          Scroll() {
            Row({ space: 6 }) {
              Button('Esc').height(28).fontSize(11).backgroundColor('#1D2330').fontColor('#E6EAF2')
                .onClick(() => this.callTerminalJs('window.airhand && window.airhand.key("Escape", 0)'))
              Button('Tab').height(28).fontSize(11).backgroundColor('#1D2330').fontColor('#E6EAF2')
                .onClick(() => this.callTerminalJs('window.airhand && window.airhand.key("Tab", 0)'))
              Button('Ctrl+C').height(28).fontSize(11).backgroundColor('#38232A').fontColor('#FF9AA2')
                .onClick(() => this.callTerminalJs('window.airhand && window.airhand.text("c", 4)'))
              Button('Ctrl+D').height(28).fontSize(11).backgroundColor('#1D2330').fontColor('#E6EAF2')
                .onClick(() => this.callTerminalJs('window.airhand && window.airhand.text("d", 4)'))
              Button('Ctrl+Z').height(28).fontSize(11).backgroundColor('#1D2330').fontColor('#E6EAF2')
                .onClick(() => this.callTerminalJs('window.airhand && window.airhand.text("z", 4)'))
              Button('↑').height(28).fontSize(12).backgroundColor('#1D2330').fontColor('#E6EAF2')
                .onClick(() => this.callTerminalJs('window.airhand && window.airhand.key("ArrowUp", 0)'))
              Button('↓').height(28).fontSize(12).backgroundColor('#1D2330').fontColor('#E6EAF2')
                .onClick(() => this.callTerminalJs('window.airhand && window.airhand.key("ArrowDown", 0)'))
              Button('←').height(28).fontSize(12).backgroundColor('#1D2330').fontColor('#E6EAF2')
                .onClick(() => this.callTerminalJs('window.airhand && window.airhand.key("ArrowLeft", 0)'))
              Button('→').height(28).fontSize(12).backgroundColor('#1D2330').fontColor('#E6EAF2')
                .onClick(() => this.callTerminalJs('window.airhand && window.airhand.key("ArrowRight", 0)'))
            }
          }
          .scrollable(ScrollDirection.Horizontal)
          .scrollBar(BarState.Off)

          Row({ space: 8 }) {
            TextInput({ text: this.textInput, placeholder: '输入命令或文本（点发送或回车执行）' })
              .layoutWeight(1)
              .height(38)
              .fontSize(14)
              .fontColor('#FFFFFF')
              .placeholderColor('#6C7385')
              .backgroundColor('#0F1219')
              .borderRadius(8)
              .onChange((v: string) => {
                this.textInput = v;
              })
              .onSubmit(() => {
                this.ctl.sendTerminalInput(`${this.textInput}\r`);
                this.textInput = '';
              })

            Button('发送')
              .height(38)
              .fontSize(13)
              .backgroundColor('#4D7CFE')
              .fontColor('#FFFFFF')
              .borderRadius(8)
              .onClick(() => {
                this.ctl.sendTerminalInput(`${this.textInput}\r`);
                this.textInput = '';
              })
          }
        }
        .padding({ left: 10, right: 10, top: 8, bottom: 10 })
        .backgroundColor('#141822')
      }
    }
    .width('100%')
    .height('100%')
    .backgroundColor('#0B0D14')
  }
}
