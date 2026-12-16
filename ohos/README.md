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

在远程桌面点「键盘」→「中文」，用 26 键输入 `nihao`，或在九宫格依次点 `64426`。每个拼音字母只点一次，ü 用 v。点候选字词发送，用左右箭头翻页。空格和回车会选中当前页第一项，拼音为空时才发送空格或回车。

退格先删未提交的拼音。收起键盘、切换布局或断开会话都会清空未提交的拼音。内置词表离线使用，遇到生僻字或需要联想输入时可点「系统」。

字表由 [Unicode 17.0 Unihan](https://www.unicode.org/Public/17.0.0/ucd/Unihan.zip) 生成，[许可文件](entry/src/main/resources/rawfile/UNICODE-LICENSE.txt) 随包分发。常规构建直接使用仓库中的字表。维护字表时在仓库根目录运行 `python3 ohos/scripts/generate-pinyin.py`，键盘回归测试运行 `node --test client/tests/ohos-keyboard.test.ts`。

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
