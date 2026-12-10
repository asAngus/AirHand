import { fileIo as fs, picker } from '@kit.CoreFileKit';
import { promptAction, router } from '@kit.ArkUI';
import { ActiveSessionSnapshot, AirhandController } from '../model/AirhandController';
import { ClipboardFileEntry } from '../model/Types';

@Entry
@Component
struct FileTransferPage {
  private ctl: AirhandController = AirhandController.get();
  private unsub: (() => void) | null = null;

  @State session: ActiveSessionSnapshot | null = null;
  @State currentPath: string[] = [];
  @State entries: ClipboardFileEntry[] = [];
  @State loading: boolean = false;
  @State statusMsg: string = '';

  aboutToAppear(): void {
    this.session = this.ctl.getSession();
    this.refreshEntries();
    this.unsub = this.ctl.subscribe(() => {
      this.session = this.ctl.getSession();
      this.refreshEntries();
    });
  }

  aboutToDisappear(): void {
    if (this.unsub) {
      this.unsub();
      this.unsub = null;
    }
  }

  private refreshEntries(): void {
    const offer = this.session?.clipboardOffer;
    if (!offer) {
      this.entries = [];
      return;
    }
    if (this.currentPath.length === 0) {
      this.entries = offer.items;
      return;
    }
    this.loading = true;
    this.ctl.listRemoteDir(offer.key, this.currentPath).then((list: ClipboardFileEntry[]) => {
      this.entries = list;
      this.loading = false;
    }).catch((err: Error) => {
      this.loading = false;
      this.statusMsg = `读取目录失败: ${err.message}`;
    });
  }

  private async pickAndSendLocalFiles(): Promise<void> {
    const ctx = this.ctl.getContext();
    if (!ctx) return;
    try {
      const docPicker = new picker.DocumentViewPicker(ctx);
      const opts = new picker.DocumentSelectOptions();
      opts.maxSelectNumber = 1;
      const uris = await docPicker.select(opts);
      if (!uris || uris.length === 0) return;

      const srcUri = uris[0];
      const decoded = decodeURIComponent(srcUri);
      const name = decoded.split('/').pop() || `file_${Date.now()}`;
      const cachePath = `${ctx.cacheDir}/${name}`;

      const srcFile = fs.openSync(srcUri, fs.OpenMode.READ_ONLY);
      const dstFile = fs.openSync(cachePath, fs.OpenMode.CREATE | fs.OpenMode.READ_WRITE | fs.OpenMode.TRUNC);
      fs.copyFileSync(srcFile.fd, dstFile.fd);
      fs.closeSync(srcFile);
      fs.closeSync(dstFile);

      const err = this.ctl.offerLocalFile(name, cachePath);
      if (err) {
        this.statusMsg = `发送失败: ${err}`;
      } else {
        this.statusMsg = `已将「${name}」放到对端剪贴板，可在对方电脑直接 Ctrl+V 粘贴`;
        promptAction.showToast({ message: '文件已发送至对方剪贴板' });
      }
    } catch (e) {
      this.statusMsg = `选择文件失败: ${JSON.stringify(e)}`;
    }
  }

  private async downloadFile(entry: ClipboardFileEntry): Promise<void> {
    const offer = this.session?.clipboardOffer;
    const ctx = this.ctl.getContext();
    if (!offer || !ctx || entry.kind !== 'file') return;

    const fileName = entry.path[entry.path.length - 1] || 'airhand_file';
    const localTemp = `${ctx.filesDir}/${fileName}`;
    this.loading = true;
    this.statusMsg = `正在下载 ${fileName}…`;
    try {
      const bytes = await this.ctl.downloadRemoteFile(offer.key, entry, localTemp);
      this.loading = false;
      this.statusMsg = `下载完成 (${bytes} 字节)，请选择保存位置`;
      try {
        const docPicker = new picker.DocumentViewPicker(ctx);
        const saveOpts = new picker.DocumentSaveOptions();
        saveOpts.newFileNames = [fileName];
        const savedUris = await docPicker.save(saveOpts);
        if (savedUris && savedUris.length > 0) {
          const src = fs.openSync(localTemp, fs.OpenMode.READ_ONLY);
          const dst = fs.openSync(savedUris[0], fs.OpenMode.CREATE | fs.OpenMode.WRITE_ONLY | fs.OpenMode.TRUNC);
          fs.copyFileSync(src.fd, dst.fd);
          fs.closeSync(src);
          fs.closeSync(dst);
          this.statusMsg = `已保存「${fileName}」到用户目录`;
          promptAction.showToast({ message: `已保存 ${fileName}` });
        }
      } catch (saveErr) {
        this.statusMsg = `已缓存至应用目录: ${localTemp}`;
      }
    } catch (e) {
      this.loading = false;
      this.statusMsg = `下载失败: ${JSON.stringify(e)}`;
    }
  }

  private formatSize(bytes: number): string {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
  }

  build() {
    Column({ space: 12 }) {
      Row({ space: 10 }) {
        Button('返回')
          .height(34)
          .fontSize(13)
          .backgroundColor('#1E2433')
          .fontColor('#D5D8E2')
          .onClick(() => router.back())
        Text('剪贴板文件传输')
          .fontSize(18)
          .fontWeight(FontWeight.Bold)
          .fontColor('#FFFFFF')
          .layoutWeight(1)
        Button('发送本地文件')
          .height(34)
          .fontSize(13)
          .backgroundColor('#4D7CFE')
          .fontColor('#FFFFFF')
          .onClick(() => this.pickAndSendLocalFiles())
      }
      .width('100%')
      .padding({ left: 16, right: 16, top: 14 })

      if (this.statusMsg.length > 0) {
        Text(this.statusMsg)
          .fontSize(12)
          .fontColor('#5EE3B0')
          .padding({ left: 16, right: 16 })
          .width('100%')
      }

      if (this.currentPath.length > 0) {
        Row({ space: 8 }) {
          Button('返回上一级')
            .height(30)
            .fontSize(12)
            .backgroundColor('#222A3A')
            .fontColor('#E6EAF2')
            .onClick(() => {
              this.currentPath = this.currentPath.slice(0, this.currentPath.length - 1);
              this.refreshEntries();
            })
          Text(`/${this.currentPath.join('/')}`)
            .fontSize(12)
            .fontColor('#8E97AD')
        }
        .padding({ left: 16, right: 16 })
        .width('100%')
      }

      if (!this.session?.clipboardOffer) {
        Column({ space: 8 }) {
          Text('暂无远端复制的文件')
            .fontSize(15)
            .fontColor('#8E97AD')
          Text('在被控端电脑上选中文件并 Ctrl+C / Command+C 复制后，会自动出现在这里；也可点右上角向对方发送本地文件。')
            .fontSize(12)
            .fontColor('#5F677A')
            .textAlign(TextAlign.Center)
        }
        .width('100%')
        .padding(32)
        .alignItems(HorizontalAlign.Center)
      } else {
        List({ space: 8 }) {
          ForEach(this.entries, (entry: ClipboardFileEntry) => {
            ListItem() {
              Row({ space: 12 }) {
                Column({ space: 2 }) {
                  Text(entry.path[entry.path.length - 1] ?? '')
                    .fontSize(15)
                    .fontColor('#FFFFFF')
                    .maxLines(1)
                  Text(entry.kind === 'dir' ? '文件夹' : this.formatSize(entry.size))
                    .fontSize(12)
                    .fontColor('#8E97AD')
                }
                .layoutWeight(1)
                .alignItems(HorizontalAlign.Start)

                Button(entry.kind === 'dir' ? '打开' : '下载')
                  .height(32)
                  .fontSize(12)
                  .backgroundColor(entry.kind === 'dir' ? '#252D3D' : '#35D49A')
                  .fontColor(entry.kind === 'dir' ? '#E6EAF2' : '#0F1219')
                  .onClick(() => {
                    if (entry.kind === 'dir') {
                      this.currentPath = entry.path;
                      this.refreshEntries();
                    } else {
                      this.downloadFile(entry);
                    }
                  })
              }
              .width('100%')
              .padding(14)
              .backgroundColor('#171C27')
              .borderRadius(12)
            }
          }, (entry: ClipboardFileEntry) => `${entry.kind}:${entry.path.join('/')}`)
        }
        .layoutWeight(1)
        .padding({ left: 16, right: 16, bottom: 16 })
      }
    }
    .width('100%')
    .height('100%')
    .backgroundColor('#0F1219')
  }
}
