<img src="screenshots/logo.png" width="96" alt="ObTrans">

# ObTrans

**简体中文** · [English](README.en.md)

免费开源的中英翻译工具，支持 Windows 和 macOS。常驻托盘（菜单栏）：按快捷键弹出窗口，输入单词或贴一段长文就出译文；
框选屏幕上任何地方的文字直接翻译；原文、译文都能朗读。

小而轻：Windows 版是一个约 0.5 MB 的原生 exe，用 Rust 和纯 Win32 写成，在托盘待命时只占约 2 MB 内存。

<img src="screenshots/main.png" width="360" alt="翻译窗口"> <img src="screenshots/settings.png" width="457" alt="设置">

## 功能

- **快捷键弹窗**：`Ctrl+Alt+T`（Mac：`⌃⌥T`）弹出窗口，再按一下收起。`Enter` 翻译，`Shift+Enter` 换行，
  `Esc` 收起。原文框右上角的 ✕ 清空原文和译文。
- **划词翻译**：在任何程序里选中文字再按快捷键，文字会带进窗口直接翻译。程序支持 UI Automation（Mac：辅助功能）的，
  直接读选区（不按键、不碰剪贴板）；不支持的，模拟按一次 Ctrl+Insert（Mac：⌘C）复制，读完把剪贴板原样放回。
  Windows 上以管理员身份运行的窗口（比如管理员终端），ObTrans 也要以管理员身份运行才取得到；Mac 上要在
  「系统设置 → 隐私与安全性 → 辅助功能」里打开 ObTrans。取不到时窗口里会提示。
- **单词和长文**：查英文单词时显示英美音标，并按词性列出词典释义；长文自动分段，按顺序翻译。
- **截图翻译**：`Ctrl+Alt+O`（Mac：`⌃⌥O`）冻结屏幕（Mac 用系统截图的十字光标，同 ⌘⇧4），框选一块文字，识别后放进窗口直接翻译。用的是系统自带的 OCR，
  不用下载模型：Windows 11 用截图工具的引擎（最准，中英混排也行），没有就退回 Windows 自带的 OCR；Mac 用 Vision。
- **屏幕翻译**：`Ctrl+Alt+P`（Mac：`⌃⌥P`）同样框选一块，译文直接盖在屏幕上原文的位置：一条光带扫过，原文就变成了中文。
  不管原文是英文、日文还是别的，一律译成中文；本来就是中文的行不动。译好的这一块像贴图一样钉在屏幕上：
  拖动挪位置，滚轮缩放，`Ctrl+C`（Mac：`⌘C`）复制译文，双击或 `Esc` 关掉，右键还能复制原文、放进翻译窗口。
- **方向**：默认自动判断中译英还是英译中，也可以在方向菜单里定死成「英 → 中」或「中 → 英」，选了会记住。
- **翻译引擎**：默认 Google 翻译（免费，不用 Key）。在「设置 → 翻译引擎」里添加自己的 AI 服务：
  OpenAI 兼容接口的（DeepSeek、OpenAI、本机的模型等）或 Anthropic 接口的（Claude）。添加时可以选预设，
  帮你填好地址和模型；Key 保存在本机（Windows 用 DPAPI 加密，Mac 存在程序的设置里）。
- **朗读**：系统自带的语音，离线。
- 跟随系统代理设置（Google 在国内要靠它），跟随系统的浅色 / 深色主题。

窗口能最大化；两个文本框中间那一行的空白处可以上下拖，调两个框的高度；框里的字号在「设置 → 常规」里调。

## 下载

到 [Releases](https://github.com/obroom/obtrans/releases/latest) 下载最新版。

- **Windows**：下载 `obtrans-版本号-windows-x64.zip`，解压后运行 `obtrans.exe`，不用安装。exe 没有代码签名，
  第一次运行如果被 SmartScreen 拦下，点「更多信息 → 仍要运行」。
- **Mac**：下载 `obtrans-版本号-macos.dmg`，打开后把 ObTrans 拖进「应用程序」。已经过苹果公证。用到时系统会要两个权限，在「系统设置 → 隐私与安全性」里打开 ObTrans：
  - 「辅助功能」：划词翻译要它读别的程序里选中的文字；
  - 「录屏与系统录音」（macOS 14 及更早叫「屏幕录制」）：截图翻译和屏幕翻译要它截屏（屏幕翻译授权后要重开 ObTrans 才生效）。

## 编译

### Windows

```powershell
git clone https://github.com/obroom/obtrans
cd obtrans
cargo build --release -p obtrans      # target\release\obtrans.exe
cargo test
```

C 运行库是静态链接的（`.cargo/config.toml`），没装 VC++ 运行库的干净 Windows 上也能直接运行。
`obtrans.exe --tray` 启动时不弹窗口（「开机启动」用的就是它）。

下面几个测试要真的联网 / 用到系统组件 / 出声，平时不跑：

```powershell
cargo test -p obtrans live -- --ignored --nocapture      # 真的用 Google 翻译一次
cargo test -p obtrans engines -- --ignored --nocapture   # 两个 OCR 引擎各认一张图
cargo test -p obtrans speaks -- --ignored                # 朗读半秒
```

### macOS

在装好 rustup 和 Xcode 命令行工具的 Mac 上：

```sh
sh mac/build.sh      # 产物: mac/dist/ObTrans.app (Apple 芯片和 Intel 通用)
```

钥匙串里有 Developer ID 证书就用它签名，没有就用本机签名，只能在自己的 Mac 上用。要的权限同上（「辅助功能」「录屏与系统录音」）。
本机签名每次重新编译都会变，系统会把它当成新程序，这两个权限要关掉再打开一次；用证书签的不会变。

要发给别人，打成公证过的 dmg：

```sh
xcrun notarytool store-credentials obroom      # 只做一次: 按提示填 Apple ID、App 专用密码、团队号
NOTARY_PROFILE=obroom sh mac/package.sh        # 产物: mac/dist/obtrans-v版本号-macos.dmg
```

## 代码结构

```
core/   翻译逻辑 (Rust): 判断方向、各引擎的请求和响应、长文切块、OCR 的多行按位置合并成段落。不联网不碰界面, 两个平台共用
win/    Windows 程序 (Rust + Win32 + obui)
mac/    Mac 程序 (Swift + AppKit), 把 core 编成静态库链接进去
```

联网用各平台自己的系统接口（Windows 是 WinHTTP，Mac 是 URLSession），所以不带 HTTP / TLS 库，系统代理自然生效。
接口有变动（比如 Google 换了参数）只改 `core`，两个平台一起修好。

- 配置在 `%APPDATA%\ObTrans\config.json`（Key 用 DPAPI 加密）；Mac 在 `~/Library/Preferences/com.obroom.ObTrans.plist`（Key 是明文）。
- 第一次截图翻译会把截图工具的 OCR 引擎（约 110 MB）拷到 `%APPDATA%\ObTrans\oneocr\`：
  系统不让直接加载应用包里的 DLL，拷出来才能用。
- 改图标：图标来自 Obroom 图标套装（S4-C1）。Windows 换 `win/assets/obtrans.ico`；Mac 换 `mac/AppIcon.icns` 和菜单栏的单色模板图 `mac/MenuIcon.png`（18 px）、`mac/MenuIcon@2x.png`（36 px）。

## 用到的

- [obui](https://github.com/obroom/obui)：Obroom 程序共用的 Win32 界面零件（卡片、对话框、深色模式），MIT 许可，
  由 Cargo 从 GitHub 拉取。
- 截图工具 OCR 引擎（`oneocr.dll`）的调用方式来自社区项目 [AuroraWright/oneocr](https://github.com/AuroraWright/oneocr)。
  ObTrans 不分发这个引擎，用的是系统里随截图工具装好的那份；没有就退回 Windows 自带的 OCR。
- 英文单词的音标来自有道词典的网页接口（和 Google 翻译的免费接口一样，都是非官方的）。

## 系统要求

- Windows 10 及以上，x64。最准的 OCR 要 Windows 11 的截图工具；Windows 10 上要给中文或英文装上 OCR 语言包
  （设置 → 时间和语言 → 语言）。
- macOS 13 及以上。
- 在 Windows 上编译：Rust 1.88+（edition 2024）、MSVC 工具链，以及 Windows SDK（`rc.exe` 用来嵌入图标和版本信息）。

## 许可证

ObTrans 是自由软件，采用 [GNU 通用公共许可证第 3 版（仅限该版本）](LICENSE)（SPDX：`GPL-3.0-only`）。
作者也可以按其他条款授权；需要商业许可，请通过 GitHub 联系作者。

欢迎贡献代码。提交贡献即表示你同意作者以 GPL 以及其他许可证分发你的贡献。

Google 翻译、DeepSeek、OpenAI、Claude、Windows 和 macOS 是各自所有者的商标。ObTrans 与它们没有关联。
