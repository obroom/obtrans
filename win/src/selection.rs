//! 按翻译快捷键时, 把前台程序里选中的文字取过来 (划词翻译)。阻塞, 在后台线程调。
//!
//! 两级, 先问后按:
//! 1. **UIA TextPattern**: 直接问焦点控件选中了什么。不按任何键、不碰剪贴板。
//!    Windows Terminal、记事本、Word、浏览器等都支持。焦点控件只要答得上来就以它为准:
//!    没选中就是没选中, 不再往下试 (编辑器里没选中时按复制键会复制整行, 那就成了误翻)。
//! 2. **模拟复制**: 答不上来的程序, 等用户松开快捷键的修饰键, 发复制键, 等剪贴板变了读出文字,
//!    再把剪贴板原样放回去 (文字、图片、文件列表… 所有能拷的格式)。
//!    复制键用 **Ctrl+Insert** 不用 Ctrl+C: 两个都是 Windows 的标准复制键, 浏览器、Office、记事本、VS Code、
//!    JetBrains 都认; 但 Ctrl+C 在终端里 (包括 IDE 里不支持 UIA 的终端) 没选中时会中断正在跑的程序,
//!    Ctrl+Insert 在哪儿都不会。某个程序不认它, 最坏也只是当成没选中。
//!    系统控制台再保险一层: 整个不走这一级 (思路同 hotkit 的 terminal_copy)。

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTextPattern, UIA_TextPatternId};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::GetClassNameW;
use windows::core::{Interface, w};

/// 终端的窗口类名: 不对它们模拟复制键
const TERMINALS: [&str; 6] = ["ConsoleWindowClass", "CASCADIA_HOSTING_WINDOW_CLASS", "mintty", "PuTTY", "VirtualConsoleClass", "KiTTY"];
/// 等用户松开 Ctrl / Alt / Shift / Win 最多这么久, 到点还按着就替他松开 (不然发出去的是 Ctrl+Alt+C)
const RELEASE_WAIT: Duration = Duration::from_millis(600);
/// 发了复制键之后等剪贴板变化最多这么久; 没变 = 没选中 (或这个程序不认复制键)
const COPY_WAIT: Duration = Duration::from_millis(500);

/// 取选区的结果
pub enum Grabbed {
    Text(String),
    /// 没选中, 或者取不到
    Nothing,
    /// 前台窗口是以管理员身份运行的, 我们不是: 系统不让读它, 也不让往里发按键 (UIPI), 两级都没用
    Elevated,
}

/// fg = 按快捷键那一刻的前台窗口; recent_copy = 它刚 (10 秒内) 往剪贴板写过东西、之后剪贴板没再变。
///
/// 后者是给「选中即复制」的程序的: Claude Code 这类自己接管鼠标的终端界面, 选区是它自己画的,
/// 终端 (和 UIA) 都不知道有选区, 但它选中时已经把文字写进了剪贴板; 开了 copyOnSelect 的终端同理。
/// 读不到选区时就用剪贴板里这段 (剪贴板本来就是它, 不用还原)
pub fn grab(fg: HWND, recent_copy: bool) -> Grabbed {
    if blocked_by_elevation(fg) {
        log::info!("selection: foreground runs as administrator and we don't, can't read it");
        return Grabbed::Elevated;
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let from_clipboard = || {
        log::info!("selection: none found, but the app just copied: using the clipboard");
        with_clipboard(|| unsafe { read_text() }).flatten().and_then(clean)
    };
    let text = match by_uia() {
        Some(Some(t)) => {
            log::info!("selection: uia -> {} chars", t.chars().count());
            Some(t)
        }
        Some(None) if recent_copy => from_clipboard(),
        Some(None) => {
            log::info!("selection: uia says nothing is selected");
            None
        }
        None if recent_copy => from_clipboard(),
        None if is_terminal(fg) => {
            log::info!("selection: terminal without UIA, not sending the copy key");
            None
        }
        None => by_copy(),
    };
    text.map_or(Grabbed::Nothing, Grabbed::Text)
}

/// 前台窗口的权限比我们高 (它是管理员、我们不是)
fn blocked_by_elevation(fg: HWND) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    if elevated(std::process::id()) == Some(true) {
        return false;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(fg, Some(&mut pid)) };
    // 连它的权限令牌都打不开, 就是它比我们高
    pid != 0 && elevated(pid) != Some(false)
}

/// 进程是不是以管理员身份运行; None = 问不出来 (打不开它)
fn elevated(pid: u32) -> Option<bool> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
    use windows::Win32::System::Threading::{OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut token = HANDLE::default();
        let opened = OpenProcessToken(process, TOKEN_QUERY, &mut token);
        let _ = CloseHandle(process);
        opened.ok()?;
        let mut e = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let ok = GetTokenInformation(token, TokenElevation, Some(&mut e as *mut TOKEN_ELEVATION as *mut _), std::mem::size_of::<TOKEN_ELEVATION>() as u32, &mut len);
        let _ = CloseHandle(token);
        ok.ok()?;
        Some(e.TokenIsElevated != 0)
    }
}

fn clean(s: String) -> Option<String> {
    let s = s.trim().to_string();
    (!s.is_empty()).then_some(s)
}

// ───────────── 第 1 级: UIA ─────────────

/// Some(答案) = 焦点控件支持 TextPattern (答案里 None 是没选中); None = 问不出来, 走第 2 级
fn by_uia() -> Option<Option<String>> {
    let uia: IUIAutomation = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.inspect_err(|e| log::warn!("selection: uia unavailable: {e}")).ok()?;
    let focused = unsafe { uia.GetFocusedElement() }.inspect_err(|e| log::info!("selection: no focused element: {e}")).ok()?;
    let answer = selected_text(&focused);
    if answer.is_none() {
        let class = unsafe { focused.CurrentClassName() }.map(|c| c.to_string()).unwrap_or_default();
        log::info!("selection: focused element ({class}) has no text pattern");
    }
    answer
}

/// 控件的 TextPattern 里选中的文字 (多段选区用换行接起来)
fn selected_text(elem: &IUIAutomationElement) -> Option<Option<String>> {
    unsafe {
        let pattern = elem.GetCurrentPattern(UIA_TextPatternId).ok()?.cast::<IUIAutomationTextPattern>().ok()?;
        let ranges = pattern.GetSelection().ok()?;
        let mut parts = Vec::new();
        for i in 0..ranges.Length().ok()? {
            // -1 = 不限长度: 选了一整篇也全拿过来 (长文翻译本来就要它)
            let t = ranges.GetElement(i).ok()?.GetText(-1).ok()?.to_string();
            if !t.trim().is_empty() {
                parts.push(t);
            }
        }
        Some(clean(parts.join("\n")))
    }
}

fn is_terminal(hwnd: HWND) -> bool {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    let class = String::from_utf16_lossy(&buf[..n]);
    TERMINALS.iter().any(|t| class.starts_with(t))
}

// ───────────── 第 2 级: 模拟复制 ─────────────

const MODIFIERS: [VIRTUAL_KEY; 5] = [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN];

fn held(vk: VIRTUAL_KEY) -> bool {
    (unsafe { GetAsyncKeyState(vk.0 as i32) } as u16 & 0x8000) != 0
}

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    let mut flags = if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) };
    // Insert 是扩展键: 不带这个标志, 程序收到的是小键盘上的 0 (关着 NumLock 时的 Ins)
    if vk == VK_INSERT {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, dwFlags: flags, ..Default::default() } } }
}

fn by_copy() -> Option<String> {
    // 用户的手指还按着快捷键的 Ctrl / Alt: 这时发复制键, 程序收到的是 Ctrl+Alt+Insert。先等他松开
    let start = Instant::now();
    while MODIFIERS.iter().any(|k| held(*k)) && start.elapsed() < RELEASE_WAIT {
        std::thread::sleep(Duration::from_millis(10));
    }
    let still: Vec<INPUT> = MODIFIERS.iter().filter(|k| held(**k)).map(|k| key(*k, true)).collect();
    if !still.is_empty() {
        unsafe { SendInput(&still, std::mem::size_of::<INPUT>() as i32) };
    }

    // 先把剪贴板存下来, 复制完原样放回去
    let saved = Snapshot::take();
    let seq = unsafe { GetClipboardSequenceNumber() };
    let copy = [key(VK_CONTROL, false), key(VK_INSERT, false), key(VK_INSERT, true), key(VK_CONTROL, true)];
    unsafe { SendInput(&copy, std::mem::size_of::<INPUT>() as i32) };

    let start = Instant::now();
    while unsafe { GetClipboardSequenceNumber() } == seq {
        if start.elapsed() > COPY_WAIT {
            log::info!("selection: clipboard unchanged after Ctrl+Insert, nothing selected");
            return None; // 剪贴板没动过, 不用放回
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    // 序号一变程序可能还在往里写 (一次复制写好几种格式): 打得开剪贴板才算它写完了
    let text = with_clipboard(|| unsafe { read_text() }).flatten();
    if let Some(saved) = saved {
        saved.restore();
    }
    log::info!("selection: copied {} chars", text.as_deref().map_or(0, |s| s.chars().count()));
    text.and_then(clean)
}

/// 打开剪贴板做点事。别的程序正占着时 (比如刚复制完还没关) 重试一会儿
fn with_clipboard<R>(f: impl FnOnce() -> R) -> Option<R> {
    let start = Instant::now();
    while unsafe { OpenClipboard(None) }.is_err() {
        if start.elapsed() > Duration::from_millis(300) {
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let r = f();
    unsafe {
        let _ = CloseClipboard();
    }
    Some(r)
}

const CF_UNICODETEXT: u32 = 13;

/// 把一段文字放进剪贴板 (截图翻译的「复制译文」)
pub fn copy_text(text: &str) {
    let bytes: Vec<u8> = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    let done = with_clipboard(|| unsafe {
        let _ = EmptyClipboard();
        put(CF_UNICODETEXT, &bytes);
    });
    if done.is_none() {
        log::warn!("selection: could not open the clipboard to copy");
    }
}

/// 剪贴板已经打开的前提下读 Unicode 文字
unsafe fn read_text() -> Option<String> {
    unsafe {
        let h = GetClipboardData(CF_UNICODETEXT).ok()?;
        let p = GlobalLock(HGLOBAL(h.0)) as *const u16;
        if p.is_null() {
            return None;
        }
        let max = GlobalSize(HGLOBAL(h.0)) / 2;
        let len = (0..max).find(|&i| *p.add(i) == 0).unwrap_or(max);
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
        let _ = GlobalUnlock(HGLOBAL(h.0));
        Some(s)
    }
}

/// 剪贴板里每种格式的原始字节。只认放在全局内存里的格式 (文字、HTML、图片的 DIB、文件列表…都是);
/// GDI 句柄类的 (CF_BITMAP 等) 跳过: 系统会从 DIB 自动生成它们
struct Snapshot(Vec<(u32, Vec<u8>)>);

/// 存了也没法原样放回的格式: GDI 句柄 (位图 / 调色板 / 图元文件) 和自绘格式
const NOT_MEMORY: [u32; 8] = [2, 3, 9, 14, 0x80, 0x82, 0x83, 0x8E];

impl Snapshot {
    fn take() -> Option<Snapshot> {
        with_clipboard(|| unsafe {
            let mut items = Vec::new();
            let mut fmt = EnumClipboardFormats(0);
            while fmt != 0 {
                if !NOT_MEMORY.contains(&fmt)
                    && let Ok(h) = GetClipboardData(fmt)
                {
                    let size = GlobalSize(HGLOBAL(h.0));
                    let p = GlobalLock(HGLOBAL(h.0)) as *const u8;
                    if size > 0 && !p.is_null() {
                        items.push((fmt, std::slice::from_raw_parts(p, size).to_vec()));
                        let _ = GlobalUnlock(HGLOBAL(h.0));
                    }
                }
                fmt = EnumClipboardFormats(fmt);
            }
            Snapshot(items)
        })
    }

    fn restore(self) {
        let ok = with_clipboard(|| unsafe {
            let _ = EmptyClipboard();
            for (fmt, bytes) in &self.0 {
                put(*fmt, bytes);
            }
            // 告诉剪贴板历史 (Win+V、各种剪贴板管理器) 这次是放回原样, 别再记一条
            for name in [w!("ExcludeClipboardContentFromMonitorProcessing"), w!("CanIncludeInClipboardHistory")] {
                put(RegisterClipboardFormatW(name), &0u32.to_le_bytes());
            }
        });
        if ok.is_none() {
            log::warn!("selection: could not reopen the clipboard to restore it");
        }
    }
}

/// 剪贴板已经打开的前提下放一种格式进去
unsafe fn put(fmt: u32, bytes: &[u8]) {
    unsafe {
        let Ok(h) = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)) else { return };
        let p = GlobalLock(h) as *mut u8;
        if p.is_null() {
            let _ = GlobalFree(Some(h));
            return;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        let _ = GlobalUnlock(h);
        // 放进去了内存就归剪贴板管; 没放进去要自己释放
        if SetClipboardData(fmt, Some(HANDLE(h.0))).is_err() {
            let _ = GlobalFree(Some(h));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::*;

    /// UIA 读选区: 一个 RichEdit 框 (记事本、写字板那种, 原生带 TextPattern), 选中中间一段, 按窗口句柄问 (不用抢焦点)。
    /// 经典的 EDIT 框在 UIA 里只有 Value 没有 TextPattern (实测), 它走第 2 级复制。
    /// 框建在另一个线程里并让它处理消息: UIA 要给窗口发消息问话, 问话的线程自己没法同时回答
    #[test]
    fn reads_selection_through_uia() {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        let (tx, rx) = std::sync::mpsc::channel();
        let ui = std::thread::spawn(move || unsafe {
            let hinst = GetModuleHandleW(None).unwrap();
            let _ = windows::Win32::System::LibraryLoader::LoadLibraryW(w!("Msftedit.dll"));
            // 屏幕外、不激活: 测试不抢用户的焦点, 也不在屏幕上闪一下
            let edit = CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, w!("RICHEDIT50W"), w!("hello brave new world"), WS_POPUP | WS_VISIBLE | WINDOW_STYLE(ES_MULTILINE as u32), -32000, -32000, 300, 100, None, None, Some(hinst.into()), None).unwrap();
            tx.send(edit.0 as isize).unwrap();
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                DispatchMessageW(&msg);
            }
            let _ = DestroyWindow(edit);
        });
        let edit = HWND(rx.recv().unwrap() as *mut _);
        let result = unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).unwrap();
            let elem = uia.ElementFromHandle(edit).unwrap();
            let _ = SendMessageW(edit, 0x00B1, Some(WPARAM(6)), Some(LPARAM(11))); // EM_SETSEL: 选中 "brave"
            let some = selected_text(&elem);
            let _ = SendMessageW(edit, 0x00B1, Some(WPARAM(3)), Some(LPARAM(3))); // 光标停在中间, 没选中
            let none = selected_text(&elem);
            let _ = PostMessageW(Some(edit), WM_QUIT, WPARAM(0), LPARAM(0));
            (some, none)
        };
        ui.join().unwrap();
        assert_eq!(result, (Some(Some("brave".to_string())), Some(None)));
    }

    /// 剪贴板存了再放回, 内容一字不差。会动真的剪贴板 (测完放回原样), 所以平时不跑:
    /// `cargo test -p obtrans clipboard_round_trip -- --ignored`
    #[test]
    #[ignore]
    fn clipboard_round_trip() {
        let before = Snapshot::take().expect("open clipboard");
        // 放两种格式进去: 文字和一种自定义格式
        let custom = unsafe { RegisterClipboardFormatW(w!("ObTransTest")) };
        let text: Vec<u8> = "剪贴板测试 clipboard\0".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        with_clipboard(|| unsafe {
            let _ = EmptyClipboard();
            put(CF_UNICODETEXT, &text);
            put(custom, b"raw bytes");
        })
        .unwrap();
        let snap = Snapshot::take().unwrap();
        with_clipboard(|| unsafe {
            let _ = EmptyClipboard();
        });
        snap.restore();
        let got = with_clipboard(|| unsafe { (read_text(), GetClipboardData(custom).is_ok()) }).unwrap();
        before.restore(); // 还给用户
        assert_eq!(got, (Some("剪贴板测试 clipboard".to_string()), true));
    }
}
