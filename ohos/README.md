# Airhand HarmonyOS NEXT / 6.0 (API 18+) 原生控制端

目录结构：
- `native/`：基于 `crates/airhand-mobile` 的 Rust C ABI 核心库（交叉编译为 `aarch64-unknown-linux-ohos` 的 `libairhand_ohos.so`）。
- `entry/src/main/cpp/`：C++ NDK + NAPI 桥接层：
  - `video_decoder.cpp`：`OH_VideoDecoder`（H.264 / H.265 / AV1）绑定 `XComponent` `OHNativeWindow` 硬件零拷贝渲染。
  - `audio_engine.cpp`：`OH_AudioCodec` (`audio/opus`) + `OHAudio` (`OH_AudioRenderer`) 实时播放。
  - `session_worker.cpp`：C++ 后台线程消费 Rust 会话队列并直接分发视频帧、音频帧、光标与会话事件。
  - `napi_init.cpp`：向 ArkTS 导出异步/同步控制接口及文件收发工具。
- `entry/src/main/ets/`：HarmonyOS Stage Model ArkTS 控制端界面（多服务端、桌面控制、ArkWeb `xterm.js` 远程终端、剪贴板文件收发）。

## 悬浮键盘输入中文

在远程桌面点「键盘」会直接打开手机当前的系统输入法。用平时的输入法选词，确认的文字会立即发到远端。若输入法提供拼写预览，未确认的内容会显示在 AirHand 的深色悬浮框内。收起键盘、退到后台、切换设备或断线时会清除预览。

拖动悬浮框顶部的标题栏可调整位置。键盘外观、候选栏和联想由手机输入法控制。如果输入法支持悬浮键盘，可在输入法自己的菜单中开启。

需要原来的小键盘时，点悬浮框上的「9宫格」或「26键」，再点「中文」使用离线拼音。26 键输入 `nihao`，九宫格依次点 `64426`。每个拼音字母只点一次，ü 用 v。退格先删拼音，空格和回车会选中当前页第一项。点「系统」即可切回系统输入法。系统输入法启动失败时会自动切到小键盘。

字表由 [Unicode 17.0 Unihan](https://www.unicode.org/Public/17.0.0/ucd/Unihan.zip) 生成，[许可文件](entry/src/main/resources/rawfile/UNICODE-LICENSE.txt) 随包分发。常规构建直接使用仓库中的字表。维护字表时在仓库根目录运行 `python3 ohos/scripts/generate-pinyin.py`，键盘回归测试运行 `node --test client/tests/ohos-keyboard.test.ts`。

## 调整远控快捷键

快捷栏默认先显示「Tab」和「回车」。轻点发送按键，长按后左右拖动可调整顺序，松手即保存在本机。横向滑动可以查看超出屏幕的快捷键。

系统输入法悬浮框、九宫格、26 键和「菜单」共用排序。只在部分布局或 Mac 上显示的快捷键会保留各自的位置。选词时如果快捷栏被拼音或候选词替代，完成选词后即可调整。

## 拖放文件到远程电脑

**保存到对方下载目录**　把「文件管理」或「图库」中的文件拖到首页已配对的电脑卡片。需要新版桌面接收端，且对方已允许控制。已有目标桌面会话时复用，否则临时连接，传完断开。临时连接遵守对方的断开锁屏设置。重名文件自动加编号。未确认整批保存时，请先检查对方下载目录，已完成的项目会保留。

**粘贴到指定位置**　在支持跨应用拖放的鸿蒙设备上，分屏打开 AirHand 和「文件管理」或「图库」。先在远程电脑打开目标文件夹，再将本机文件拖到该文件夹的空白处松手。也可以拖到远程系统桌面的空白处。AirHand 等待对方确认这批文件可用，再点击落点并发送粘贴快捷键。实际复制进度和重名处理由远端文件管理器显示。

一次可拖入 1 至 64 个不同名的本地文件。鸿蒙端暂不支持拖入文件夹。在远控画面中，仅观看、鼠标锁定、连接断开或画面黑边区域不接收拖放。等待期间切换会话或离开页面会取消自动粘贴。

## 复制和粘贴

在远端选中内容，用悬浮键盘或输入法辅助条上的 Ctrl+C、Ctrl+V 复制粘贴。远端为 Mac 时按钮自动切换成 Cmd+C、Cmd+V。需要把手机里的文字发到远端时，点「粘贴」。外接键盘会转发实际的 Ctrl 或 Command 键。

## 切换远端 Mac 的窗口和应用

连接 Mac 后，点「键盘」，系统输入法悬浮框和离线键盘的快捷行都有「窗口」和「应用」。正在选字时，先完成选字或清空拼音即可看到快捷行。也可以从「菜单」点「切窗口 Cmd+~」和「切应用 Cmd+Tab」。

- 「窗口」切换当前应用的窗口，发送 Command 加 Tab 上方的重音符键，不加 Shift。
- 「应用」切换到最近使用的另一个应用，发送 Command+Tab。每点一次都会完整按下并松开这组键。

使用外接键盘时先点远程画面。若鸿蒙系统拦截了组合键，使用上面的屏幕按钮即可直接发送到 Mac。

## 断开后重新连接

对方点「全部断开」后，鸿蒙端会停止自动重连。要再次连接，返回首页点原设备的「桌面」或「终端」，无需删除设备记录。若旧版本保存的重连凭证已经失效，本次手动连接会保留设备公钥，用原控制码再试一次。对方更换了控制码时，请使用新控制码，并按提示配对。

## 本地编译与真机安装步骤

1. **安装 DevEco Studio（推荐 6.0 / API 18+）**：
   从华为开发者联盟下载安装 `DevEco Studio`（macOS Apple Silicon 版）：
   https://developer.huawei.com/consumer/cn/download/

2. **编译 Rust 原生核心库 & 准备终端前端资源**：
   ```bash
   ./ohos/scripts/prepare-terminal.sh
   ./ohos/scripts/build-native.sh
   ```
   （脚本会自动查找 DevEco Studio 或环境变量 `OHOS_NDK_HOME` 里的 OpenHarmony LLVM/sysroot 工具链，生成 `ohos/entry/libs/arm64-v8a/libairhand_ohos.so`。）

3. **用 DevEco Studio 打开 `ohos/` 目录并一键签名安装到手机**：
   - 用 USB 数据线连接鸿蒙手机并打开手机「开发者选项 → USB 调试」；
   - 在 DevEco Studio 打开 `File → Project Structure → Signing Configs`，勾选 **Automatically generate signature** 登录华为账号生成真机调试签名；
   - 点击右上角 **Run (`entry`)** 即可编译 `.hap` 并自动安装到你的鸿蒙手机。
