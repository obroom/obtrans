<img src="screenshots/logo.png" width="96" alt="ObTrans">

# ObTrans

[简体中文](README.md) · **English**

A free, open-source Chinese ⇄ English translator for Windows and macOS. It waits in the tray (menu bar): press a
hotkey, type a word or paste a long text, and the translation is there. Select text anywhere on the screen to
translate it, and have either side read aloud.

Small and light: on Windows it is one native exe of about 0.5 MB, written in Rust on plain Win32, using about
2 MB of private memory while it waits in the tray.

<img src="screenshots/main.png" width="360" alt="The translation window"> <img src="screenshots/settings.png" width="457" alt="Settings">

## What it does

- **Hotkey popup** — `Ctrl+Alt+T` (macOS `⌃⌥T`) opens the window, pressing it again closes it. `Enter`
  translates, `Shift+Enter` starts a new line, `Esc` hides the window.
- **Translate the selection** — select text in any program and press the hotkey: it is brought into the window
  and translated. The selection is read through UI Automation (macOS: Accessibility) where the program supports it
  (no keys sent, clipboard untouched); otherwise ObTrans sends Ctrl+Insert (macOS: ⌘C) and puts the clipboard back
  exactly as it was. On Windows, windows that run as administrator (an elevated terminal, say) need ObTrans to run
  as administrator too; on macOS, ObTrans needs to be turned on under System Settings → Privacy & Security →
  Accessibility. The window says so when that is why nothing came over.
- **Words and long texts** — an English word also shows its British and American IPA and its dictionary meanings
  by part of speech; long texts are split into chunks and translated in order.
- **Screenshot translation** — `Ctrl+Alt+O` (macOS `⌃⌥O`) freezes the screen (macOS uses the system's screenshot
  crosshair, as with ⌘⇧4); drag a box around some text and it is recognized, put into the window and translated.
  It uses the OCR built into the system, so nothing is downloaded: on Windows 11 the engine of the Snipping Tool
  (the most accurate one, mixed Chinese and English included), otherwise the Windows OCR; on macOS, Vision.
- **Screen translation** — `Ctrl+Alt+P` (macOS `⌃⌥P`) works the same way, but the translation is drawn right on the
  screen, over the original text: a band of light sweeps across and the text turns into Chinese. Whatever the
  language of the original (English, Japanese…), the result is Chinese; lines already in Chinese are left alone.
  The translated piece stays pinned to the screen like a sticker: drag to move it, scroll to zoom, `Ctrl+C` (macOS
  `⌘C`) copies the translation, a double click or `Esc` closes it, and the right-click menu can also copy the original or send
  it to the window.
- **Direction** — detected automatically, or fixed to English → Chinese or Chinese → English from the menu.
- **Engines** — Google Translate by default (free, no key). Add your own AI services under Settings →
  Translation engines: anything with an OpenAI-compatible API (DeepSeek, OpenAI, a local model…) or the Anthropic
  API (Claude). Presets fill in the address and model; keys stay on your machine (encrypted with DPAPI on
  Windows, in the app's settings on macOS).
- **Read aloud** — the system voices, offline.
- Follows the system proxy settings, and the system's light or dark theme.
- The text size of the two boxes can be changed under Settings → General.

## Download

Get the latest version from [Releases](https://github.com/obroom/obtrans/releases/latest).

- **Windows** — download `obtrans-<version>-windows-x64.zip`, unzip it and run `obtrans.exe`; nothing to install.
  The exe is not code-signed: if SmartScreen stops it the first time, click "More info → Run anyway".
- **macOS** — download `obtrans-<version>-macos.dmg`, open it and drag ObTrans into Applications. It is
  notarized by Apple. When first needed, macOS asks for two permissions; turn ObTrans on for both under System Settings →
  Privacy & Security:
  - Accessibility — to read the selected text of other apps (translate the selection);
  - Screen & System Audio Recording (called Screen Recording on macOS 14 and earlier) — to capture the screen
    (screenshot and screen translation; screen translation needs ObTrans restarted after granting it).

## Building

### Windows

```powershell
git clone https://github.com/obroom/obtrans
cd obtrans
cargo build --release -p obtrans      # target\release\obtrans.exe
cargo test
```

The C runtime is linked statically (`.cargo/config.toml`), so the exe runs on a clean Windows without the
VC++ redistributable. `obtrans.exe --tray` starts without opening the window (that is what "Start with Windows"
uses).

### macOS

On a Mac with rustup and the Xcode command line tools:

```sh
sh mac/build.sh      # mac/dist/ObTrans.app, universal (Apple silicon and Intel)
```

The app is signed with the Developer ID certificate in your keychain, or ad hoc if there is none, which is enough for
your own Mac only. It needs the same two permissions as above. An ad hoc signature changes with every build, so macOS
sees a new app: turn both permissions off and on again after rebuilding. A certificate's signature stays the same.

To give the app to others, make a notarized .dmg:

```sh
xcrun notarytool store-credentials obroom      # once: asks for the Apple ID, an app-specific password and the team ID
NOTARY_PROFILE=obroom sh mac/package.sh        # mac/dist/obtrans-v<version>-macos.dmg
```

## How it is put together

```
core/   the translation logic in Rust: direction, requests and responses for each engine, splitting long texts,
        joining OCR lines into paragraphs. No networking and no UI, shared by both platforms
win/    the Windows app (Rust, Win32, obui)
mac/    the macOS app (Swift, AppKit), linking core as a static library
```

Requests go out through each system's own HTTP stack (WinHTTP on Windows, URLSession on macOS), so no HTTP or
TLS library is bundled and the system proxy just works.

Settings live in `%APPDATA%\ObTrans\config.json` on Windows (keys encrypted with DPAPI) and in
`~/Library/Preferences/com.obroom.ObTrans.plist` on macOS (keys in plain text).

## Built on

- [obui](https://github.com/obroom/obui) — the shared Win32 UI parts (cards, dialogs, dark mode), MIT-licensed
  and fetched from GitHub by Cargo.
- The interface of the Snipping Tool's OCR engine (`oneocr.dll`) comes from the community project
  [AuroraWright/oneocr](https://github.com/AuroraWright/oneocr). ObTrans does not ship that engine: it uses the
  copy already installed with the Snipping Tool, and falls back to the Windows OCR when there is none.
- The IPA of English words comes from Youdao Dictionary's web interface (unofficial, like Google Translate's free
  one).

## Requirements

- Windows 10 or later, x64. The best OCR needs the Snipping Tool of Windows 11; on Windows 10 install the OCR
  language pack for Chinese or English (Settings → Time & language → Language).
- macOS 13 or later.
- To build on Windows: Rust 1.88+ (edition 2024) with the MSVC toolchain, and the Windows SDK (`rc.exe` embeds
  the icon and version info).

## License

ObTrans is free software under the [GNU General Public License, version 3 only](LICENSE)
(SPDX: `GPL-3.0-only`). The author also offers it under other terms; for a commercial license, contact the
author through GitHub.

Contributions are welcome. By submitting one, you agree that the author may distribute it under the GPL and
under other licenses as well.

Google Translate, DeepSeek, OpenAI, Claude, Windows and macOS are trademarks of their respective owners. ObTrans
is not affiliated with them.
