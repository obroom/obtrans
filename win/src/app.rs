//! 翻译窗口 + 托盘图标 + 全局快捷键。全在主线程; 联网和 OCR 在后台线程, 做完投消息回来。
//!
//! 窗口关掉只是藏起来 (托盘里还在), 从托盘菜单「退出」才真退。

use std::cell::RefCell;
use std::ffi::c_void;

use obtrans_core::{Engine, Lang, Translation, detect, join, merge_lines, parse, requests};
use obui::card::{Fonts, Pal, popup_menu, rect};
use obui::win::{app_icon, client_rect, ctl_brush, dress, fill, loword, move_window, send, set_app_dark_mode, text_width, wide};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::config;

pub const CLS: PCWSTR = w!("ObTransMain");
pub const NAME: &str = "ObTrans";
/// 强调色 (开关、选中项): 蓝 #2B7DE9 (COLORREF 是 0x00BBGGRR)
pub const ACCENT: COLORREF = COLORREF(0x00E97D2B);

/// 第二个实例让已经开着的那个把窗口亮出来
pub const WM_APP_SHOW: u32 = WM_APP + 1;
const WM_APP_TRAY: u32 = WM_APP + 2;
/// 翻译完了: wParam = 第几次翻译, lParam = `Box<Result<Translation, String>>`
const WM_APP_DONE: u32 = WM_APP + 3;
/// OCR 完了: lParam = `Box<Result<String, String>>`, 0 = 取消了框选
const WM_APP_OCR: u32 = WM_APP + 4;
/// 设置改了: 重新注册快捷键、重填引擎下拉
pub const WM_APP_CONFIG: u32 = WM_APP + 5;

const HK_POPUP: i32 = 1;
const HK_OCR: i32 = 2;
const HK_SCREEN: i32 = 3;
const TIMER_OCR: usize = 1;
const TIMER_COPIED: usize = 2;
/// 取选中文字的保底时限
const TIMER_GRAB: usize = 3;
/// 同 TIMER_OCR, 屏幕翻译的
const TIMER_SCREEN: usize = 4;
/// 选中的文字取到了: wParam = 第几次取, lParam = `Box<Option<String>>`
const WM_APP_SELECTION: u32 = WM_APP + 6;

const IDC_IN: i32 = 100;
const IDC_OUT: i32 = 101;
const IDC_DIR: i32 = 102;
const IDC_ENGINE: i32 = 103;
const IDC_SPEAK_IN: i32 = 104;
const IDC_OCR: i32 = 105;
const IDC_SPEAK_OUT: i32 = 106;
const IDC_COPY: i32 = 107;
const IDC_SETTINGS: i32 = 108;
const IDC_GO: i32 = 1; // IDOK: Enter 走到这
const IDC_HIDE: i32 = 2; // IDCANCEL: Esc 走到这

// Segoe Fluent Icons 里的字
const G_SPEAK: &str = "\u{E767}";
const G_CAMERA: &str = "\u{E722}";
const G_COPY: &str = "\u{E8C8}";
const G_DONE: &str = "\u{E73E}";
const G_SETTINGS: &str = "\u{E713}";

struct State {
    hwnd: HWND,
    fonts: Fonts,
    /// 原文、译文两个框的字体 (字号在设置里调) 和它的字号
    text_font: (HFONT, u32),
    pal: Pal,
    /// 第几次翻译: 晚回来的旧结果对不上号就扔掉
    seq: usize,
    /// 当前这次翻译的原文语言
    from: Lang,
    /// 译文正文 (朗读用, 不含词典释义)
    result: String,
    /// 引擎菜单里的 (id, 名字), 顺序同菜单
    engines: Vec<(String, String)>,
    /// 两个快捷键注册上了没有 (被别的程序占了就是 false)
    hotkey_ok: [bool; 3],
    /// 点截图按钮时窗口是开着的: 取消框选后要把它亮回来
    reshow: bool,
    /// 设置是从翻译窗口的齿轮点开的 (翻译窗口为此收起了): 设置关掉后把它亮回来
    reshow_after_settings: bool,
    /// 第几次取选中文字, 和是不是正在取 (超时 / 又按了一次之后, 晚回来的结果对不上号就扔掉)
    grab_seq: usize,
    grabbing: bool,
    /// 最近一次别的程序往剪贴板写东西: (什么时候, 哪个进程, 剪贴板序号)。给「选中即复制」的程序用
    /// (Claude Code 这类自己接管鼠标的终端界面、开了 copyOnSelect 的终端): 它们的选区读不到, 但选中时已经复制了
    last_copy: Option<(std::time::Instant, u32, u32)>,
    /// 原文框占两个框总高的多少 (见 [`config::Config::split`])
    split: f32,
    /// 两个框中间能拖的那一条 (客户区的 y 范围: 原文框底 ~ 译文框顶) 和两个框的总高, layout 时算好
    band: (i32, i32),
    boxes: i32,
    /// 正在拖: (按下时的 y, 按下时的 split)
    drag: Option<(i32, f32)>,
    /// 窗口客户区最窄多宽: 中间那排按钮刚好排得下 (layout 时按按钮实际宽度算)
    min_w: i32,
    /// 按钮的说明气泡 (引擎名字被截短时, 气泡里给全名)
    tip: HWND,
    /// 引擎按钮上现在显示的字 (没变就不重设, 免得按钮每次排版都闪一下)
    engine_label: String,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// 借一下状态。里面不要给控件发消息 (控件会同步回调窗口过程, 再借就借不到了): 先把要用的拿出来再发
fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

fn main_hwnd() -> Option<HWND> {
    with(|s| s.hwnd)
}

fn item(id: i32) -> HWND {
    main_hwnd().and_then(|h| unsafe { GetDlgItem(Some(h), id) }.ok()).unwrap_or_default()
}

pub fn get_text(h: HWND) -> String {
    unsafe {
        let mut buf = vec![0u16; GetWindowTextLengthW(h) as usize + 1];
        let n = GetWindowTextW(h, &mut buf) as usize;
        String::from_utf16_lossy(&buf[..n])
    }
}

pub fn set_text(h: HWND, s: &str) {
    let w = wide(s);
    unsafe {
        let _ = SetWindowTextW(h, PCWSTR(w.as_ptr()));
    }
}

/// 系统现在是不是深色模式
fn system_dark() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let (mut v, mut n) = (1u32, 4u32);
    let _ = unsafe { RegGetValueW(HKEY_CURRENT_USER, w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"), w!("AppsUseLightTheme"), RRF_RT_REG_DWORD, None, Some(&mut v as *mut u32 as *mut c_void), Some(&mut n)) };
    // 自测用: 不改系统设置也能看另一套配色 (只在 debug 版里有)
    #[cfg(debug_assertions)]
    if let Ok(t) = std::env::var("OBTRANS_DARK") {
        return t == "1";
    }
    v == 0
}

/// 配色 (跟着系统的深浅)。ponytail: 只在启动时看一次, 运行中切系统主题要重启 ObTrans 才跟上
pub fn theme() -> (Pal, bool) {
    thread_local! { static THEME: (Pal, bool) = { let dark = system_dark(); (Pal::system(dark, ACCENT), dark) }; }
    THEME.with(|t| *t)
}

/// 把窗口弄到前台。从全局快捷键 / 托盘进来时进程不一定有前台权, 裸的 SetForegroundWindow 会静默失败
pub fn force_foreground(hwnd: HWND) {
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    unsafe {
        if SetForegroundWindow(hwnd).as_bool() {
            return;
        }
        let fg = GetForegroundWindow();
        let (fg_thread, cur) = (GetWindowThreadProcessId(fg, None), GetCurrentThreadId());
        if !fg.0.is_null() && fg_thread != 0 && fg_thread != cur {
            let _ = AttachThreadInput(cur, fg_thread, true);
            let _ = SetForegroundWindow(hwnd);
            let _ = AttachThreadInput(cur, fg_thread, false);
        }
    }
}

// ───────────── 快捷键 ─────────────

/// 快捷键的名字, 如 "Ctrl+Alt+T"; 没设 = 空串
pub fn hotkey_text(hk: config::Hotkey) -> String {
    let (mods, vk) = (hk >> 8, hk & 0xFF);
    if vk == 0 {
        return String::new();
    }
    let mut s = String::new();
    for (bit, name) in [(MOD_CONTROL.0, "Ctrl+"), (MOD_ALT.0, "Alt+"), (MOD_SHIFT.0, "Shift+"), (MOD_WIN.0, "Win+")] {
        if mods & bit != 0 {
            s.push_str(name);
        }
    }
    match vk {
        0x30..=0x39 | 0x41..=0x5A => s.push(vk as u8 as char),
        0x70..=0x87 => s.push_str(&format!("F{}", vk - 0x6F)),
        _ => {
            let mut buf = [0u16; 32];
            let sc = unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_VSC) };
            let n = unsafe { GetKeyNameTextW((sc << 16) as i32, &mut buf) } as usize;
            s.push_str(&String::from_utf16_lossy(&buf[..n]));
        }
    }
    s
}

/// 按配置 (重新) 注册三个全局快捷键
pub fn register_hotkeys() {
    let Some(hwnd) = main_hwnd() else { return };
    let cfg = config::get();
    let reg = |id: i32, hk: config::Hotkey| unsafe {
        let _ = UnregisterHotKey(Some(hwnd), id);
        hk & 0xFF == 0 || RegisterHotKey(Some(hwnd), id, HOT_KEY_MODIFIERS(hk >> 8) | MOD_NOREPEAT, hk & 0xFF).is_ok()
    };
    let ok = [reg(HK_POPUP, cfg.hotkey), reg(HK_OCR, cfg.ocr_hotkey), reg(HK_SCREEN, cfg.screen_hotkey)];
    with(|s| s.hotkey_ok = ok);
}

/// 设置窗口录快捷键时先全松开: 不然按下现在的快捷键, 来的是 WM_HOTKEY 而不是按键
pub fn suspend_hotkeys() {
    if let Some(hwnd) = main_hwnd() {
        unsafe {
            let _ = UnregisterHotKey(Some(hwnd), HK_POPUP);
            let _ = UnregisterHotKey(Some(hwnd), HK_OCR);
            let _ = UnregisterHotKey(Some(hwnd), HK_SCREEN);
        }
    }
}

pub fn hotkey_ok(i: usize) -> bool {
    with(|s| s.hotkey_ok[i]).unwrap_or(true)
}

/// 设置存盘之后叫一声: 快捷键和引擎列表跟上
pub fn config_changed() {
    if let Some(h) = main_hwnd() {
        unsafe {
            let _ = PostMessageW(Some(h), WM_APP_CONFIG, WPARAM(0), LPARAM(0));
        }
    }
}

// ───────────── 翻译 ─────────────

/// 设置窗口的「测试」: 翻一个 hello, 只等 10 秒。阻塞, 在后台线程调
pub fn test(engine: &Engine) -> Result<Translation, String> {
    let mut reqs = requests(engine, "hello", Lang::En);
    reqs.iter_mut().for_each(|r| r.timeout = 10);
    send_all(engine.kind, reqs)
}

/// 发请求、解析、接起来。阻塞, 在后台线程调
fn run(engine: &Engine, text: &str, from: Lang) -> Result<Translation, String> {
    send_all(engine.kind, requests(engine, text, from))
}

/// 挨个把请求发出去, 各块的译文接起来
pub fn send_all(kind: obtrans_core::Kind, reqs: Vec<obtrans_core::HttpReq>) -> Result<Translation, String> {
    let mut parts = Vec::new();
    for req in reqs {
        let (status, body) = crate::http::post(&req)?;
        parts.push(parse(kind, status, &body)?);
    }
    Ok(join(parts))
}

fn dir_label(from: Lang) -> &'static str {
    if from == Lang::Zh { "中 → 英" } else { "英 → 中" }
}

/// 方向按钮上的字: 定死了就是「英 → 中」, 自动时带上这段原文的判断结果, 如「自动：英 → 中」
fn dir_text(text: &str) -> String {
    match config::get().forced_lang() {
        Some(l) => dir_label(l).to_string(),
        None => format!("自动：{}", dir_label(detect(text))),
    }
}

/// 在按钮正下方弹一个菜单: items 的下标, checked = 打勾的那个; 返回选中的下标
fn menu_below(hwnd: HWND, button: HWND, items: &[&str], checked: Option<usize>) -> Option<usize> {
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(button, &mut r);
    }
    let list: Vec<(usize, &str, bool)> = items.iter().enumerate().map(|(i, t)| (i + 1, *t, true)).collect();
    popup_menu(hwnd, r, false, &list, checked.map_or(0, |c| c + 1)).checked_sub(1)
}

/// 方向菜单: 自动检测 / 英 → 中 / 中 → 英。选了就记住 (下次打开还是它), 有原文就按新方向重翻
fn pick_direction(hwnd: HWND) {
    const MODES: [&str; 3] = ["auto", "en", "zh"];
    let now = MODES.iter().position(|m| *m == config::get().direction).unwrap_or(0);
    let Some(i) = menu_below(hwnd, item(IDC_DIR), &["自动检测", "英 → 中", "中 → 英"], Some(now)) else { return };
    config::update(|c| c.direction = MODES[i].to_string());
    set_text(item(IDC_DIR), &dir_text(&get_text(item(IDC_IN))));
    translate();
}

fn pick_engine(hwnd: HWND) {
    let Some(list) = with(|s| s.engines.clone()) else { return };
    let names: Vec<&str> = list.iter().map(|(_, n)| n.as_str()).collect();
    let now = list.iter().position(|(id, _)| *id == config::get().engine);
    let Some(i) = menu_below(hwnd, item(IDC_ENGINE), &names, now) else { return };
    config::update(|c| c.engine = list[i].0.clone());
    layout(hwnd); // 按钮上换成新引擎的名字
    translate(); // 有原文的话换个引擎重翻
}

/// 按钮右边挂一个向下的小箭头, 表示点了会弹菜单 (按钮的图片列表, 悬停 / 按下的样子还是系统按钮自己的)
fn add_dropdown_arrow(button: HWND, th: i32, color: COLORREF) {
    let size = th * 2 / 3;
    unsafe {
        // 灰度抗锯齿: 转成带透明度的图时, ClearType 的彩边会串进颜色
        let font = obui::win::icon_font_q(size * 3 / 4, ANTIALIASED_QUALITY);
        let bmp = obui::win::render_glyph(0xE70D, size, font, color); // ChevronDown
        let _ = DeleteObject(font.into());
        let list = ImageList_Create(size, size, ILC_COLOR32, 1, 0);
        ImageList_Add(list, bmp, None);
        let _ = DeleteObject(bmp.into());
        let bil = BUTTON_IMAGELIST { himl: list, margin: rect(0, 0, th / 3, 0), uAlign: BUTTON_IMAGELIST_ALIGN_RIGHT };
        send(button, BCM_SETIMAGELIST, 0, &bil as *const BUTTON_IMAGELIST as isize);
    }
}

fn translate() {
    let Some(hwnd) = main_hwnd() else { return };
    let text = get_text(item(IDC_IN)).replace("\r\n", "\n");
    let text = text.trim().to_string();
    if text.is_empty() {
        return;
    }
    let forced = config::get().forced_lang();
    let Some((seq, from)) = with(|s| {
        s.seq += 1;
        s.from = forced.unwrap_or_else(|| detect(&text));
        s.result.clear();
        (s.seq, s.from)
    }) else {
        return;
    };
    set_text(item(IDC_DIR), &dir_text(&text));
    set_text(item(IDC_OUT), "翻译中…");
    let cfg = config::get();
    let engine = cfg.engine_of(&cfg.engine);
    let target = hwnd.0 as isize;
    std::thread::spawn(move || {
        // 英文单词顺便查英美音标, 跟翻译同时发 (不多等); 查到就排在词典释义前面
        let phonetic = (from == Lang::En).then(|| {
            let t = text.clone();
            std::thread::spawn(move || obtrans_core::phonetic_request(&t).and_then(|r| crate::http::post(&r).ok()).and_then(|(s, b)| obtrans_core::parse_phonetic(s, &b)))
        });
        let result = run(&engine, &text, from).map(|mut t| {
            if let Some(p) = phonetic.and_then(|h| h.join().ok()).flatten() {
                t.dict = if t.dict.is_empty() { p } else { format!("{p}\n{}", t.dict) };
            }
            t
        });
        let ptr = Box::into_raw(Box::new(result));
        // 窗口没了 (正在退出): 自己收回来
        if unsafe { PostMessageW(Some(HWND(target as *mut _)), WM_APP_DONE, WPARAM(seq), LPARAM(ptr as isize)) }.is_err() {
            drop(unsafe { Box::from_raw(ptr) });
        }
    });
}

fn on_translated(seq: usize, result: Result<Translation, String>) {
    if with(|s| s.seq) != Some(seq) {
        return; // 之后又翻了别的, 这个结果过期了
    }
    let shown = match result {
        Ok(t) => {
            let shown = if t.dict.is_empty() { t.text.clone() } else { format!("{}\n\n{}", t.text, t.dict) };
            with(|s| s.result = t.text);
            shown
        }
        Err(e) => format!("⚠ {e}"),
    };
    set_text(item(IDC_OUT), &shown.replace('\n', "\r\n"));
}

/// 引擎按钮按配置刷新 (Google + 设置里加过的服务): 按钮上的字和宽度都在 layout 里按现在用的那个重排
fn fill_engines() {
    let list = config::get().engines();
    with(|s| s.engines = list);
    if let Some(h) = main_hwnd() {
        layout(h);
        enforce_min_width(h);
    }
}

/// 名字放不进 max_w 就截短加「…」
fn ellipsize(font: HFONT, s: &str, max_w: i32) -> String {
    if text_width(font, s) <= max_w {
        return s.to_string();
    }
    let chars: Vec<char> = s.chars().collect();
    (1..chars.len()).rev().map(|n| format!("{}…", chars[..n].iter().collect::<String>())).find(|t| text_width(font, t) <= max_w).unwrap_or_else(|| "…".to_string())
}

/// 窗口比按钮那排要的还窄 (上次存的大小, 或者加了名字更长的引擎): 拉宽到刚好排得下。
/// 拖边框缩小由 WM_GETMINMAXINFO 挡着, 这里管的是不经过拖动的那几种
fn enforce_min_width(hwnd: HWND) {
    let Some(min_w) = with(|s| s.min_w) else { return };
    let cw = client_rect(hwnd).right;
    if cw >= min_w || unsafe { IsZoomed(hwnd) }.as_bool() {
        return;
    }
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(hwnd, &mut r);
        let _ = SetWindowPos(hwnd, None, 0, 0, r.right - r.left + min_w - cw, r.bottom - r.top, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

// ───────────── 窗口的显示 / 隐藏 ─────────────

/// 翻译快捷键: 窗口在最前面就收起; 否则先把前台程序里选中的文字取过来 (划词翻译), 再弹窗口。
/// 取选区在后台线程 (问 UIA / 等用户松开按键 / 等剪贴板, 都会等), 取完投 WM_APP_SELECTION 回来
fn on_popup_hotkey(hwnd: HWND) {
    unsafe {
        let fg = GetForegroundWindow();
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        // 前台是我们自己的窗口 (翻译窗口 / 设置): 没有别的程序的选区可取
        if pid == std::process::id() || fg.0.is_null() {
            show_popup(true);
            return;
        }
        let Some(seq) = with(|s| {
            s.grab_seq += 1;
            s.grabbing = true;
            s.grab_seq
        }) else {
            return;
        };
        // 保底: 某个程序卡住了 UIA 查询, 也别让用户干等
        SetTimer(Some(hwnd), TIMER_GRAB, 1500, None);
        log::info!("hotkey: grab #{seq} from pid {pid}");
        // 前台这个程序 10 秒内刚复制过、之后剪贴板没再变: 读不到选区时就用它 (每段复制只用一次, 这里就拿走)
        let recent_copy = with(|s| s.last_copy.take())
            .flatten()
            .filter(|(at, owner, copied)| *owner == pid && at.elapsed() < std::time::Duration::from_secs(10) && *copied == windows::Win32::System::DataExchange::GetClipboardSequenceNumber())
            .is_some();
        let (target, fg) = (hwnd.0 as isize, fg.0 as isize);
        std::thread::spawn(move || {
            let started = std::time::Instant::now();
            let got = crate::selection::grab(HWND(fg as *mut _), recent_copy);
            log::info!("hotkey: grab #{seq} done in {:?}", started.elapsed());
            let ptr = Box::into_raw(Box::new(got));
            if PostMessageW(Some(HWND(target as *mut _)), WM_APP_SELECTION, WPARAM(seq), LPARAM(ptr as isize)).is_err() {
                drop(Box::from_raw(ptr));
            }
        });
    }
}

/// 取选区有结果了 (seq = None: 等太久了)。有选中的文字就放进原文框直接翻, 没有就照常弹窗口
fn on_selection(seq: Option<usize>, got: crate::selection::Grabbed) {
    use crate::selection::Grabbed;
    let Some(hwnd) = main_hwnd() else { return };
    // 过期的结果 (超时之后才回来, 或者又按了一次快捷键): 不要了
    if with(|s| s.grabbing && seq.is_none_or(|n| n == s.grab_seq)) != Some(true) {
        log::info!("hotkey: grab #{seq:?} came back too late, dropped");
        return;
    }
    if seq.is_none() {
        log::warn!("hotkey: grab timed out, showing the window without the selection");
    }
    with(|s| s.grabbing = false);
    unsafe {
        let _ = KillTimer(Some(hwnd), TIMER_GRAB);
    }
    match got {
        Grabbed::Text(t) => {
            set_text(item(IDC_IN), &t.replace("\r\n", "\n").replace('\n', "\r\n"));
            log::info!("hotkey: selection {} chars put into the input", t.chars().count());
            show_popup(false);
            send(item(IDC_IN), EM_SETSEL, usize::MAX, 0); // 光标放到最后, 不全选
            translate();
        }
        Grabbed::Nothing => show_popup(false),
        // 取不到的原因说清楚 (不然用户只看到「选了没反应」); 写在译文框里, 不弹对话框打断
        Grabbed::Elevated => {
            with(|s| {
                s.seq += 1; // 作废还在路上的翻译, 免得它盖掉这条提示
                s.result.clear();
            });
            show_popup(false);
            set_text(item(IDC_OUT), "提示：刚才那个窗口是以管理员身份运行的，Windows 不让 ObTrans 读它选中的文字。\r\n要在这类窗口里划词翻译，请把 ObTrans 也以管理员身份运行。");
        }
    }
}

/// 亮出翻译窗口并把光标放进输入框。toggle = 已经在最前面时改成收起 (快捷键再按一下)
fn show_popup(toggle: bool) {
    let Some(hwnd) = main_hwnd() else { return };
    unsafe {
        if toggle && IsWindowVisible(hwnd).as_bool() && GetForegroundWindow() == hwnd {
            hide_popup();
            return;
        }
        let _ = ShowWindow(hwnd, SW_SHOW);
        force_foreground(hwnd);
        let input = item(IDC_IN);
        let _ = SetFocus(Some(input));
        // 全选: 直接打字就替换掉上一次的内容
        send(input, EM_SETSEL, 0, -1);
    }
}

fn hide_popup() {
    let Some(hwnd) = main_hwnd() else { return };
    crate::tts::stop();
    unsafe {
        // 存「没最大化时」的位置: 最大化着收起的话, GetWindowRect 拿到的是整个屏幕
        let mut wp = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        if IsWindowVisible(hwnd).as_bool() && GetWindowPlacement(hwnd, &mut wp).is_ok() {
            let r = wp.rcNormalPosition;
            let now = [r.left, r.top, r.right - r.left, r.bottom - r.top];
            if config::get().window != now {
                config::update(|c| c.window = now);
            }
        }
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

/// 截图翻译 (框到的文字放进翻译窗口) / 屏幕翻译 (screen: 译文直接显示在屏幕上原文的位置)。
/// 先把自己的窗口藏起来 (不然会被截进去), 等它从屏幕上消失再冻结画面
fn start_ocr(screen: bool) {
    let Some(hwnd) = main_hwnd() else { return };
    unsafe {
        let visible = IsWindowVisible(hwnd).as_bool();
        with(|s| s.reshow = visible);
        // 屏幕翻译一次只留一张: 上一张先关掉 (也免得被截进去)
        let shown = screen && crate::inplace::close();
        if visible {
            hide_popup();
        }
        if visible || shown {
            SetTimer(Some(hwnd), if screen { TIMER_SCREEN } else { TIMER_OCR }, 200, None);
        } else {
            begin_capture(hwnd, screen);
        }
    }
}

fn begin_capture(hwnd: HWND, screen: bool) {
    // 没开始成 (上一次还在认 / 截屏失败): 当成取消, 把刚藏起来的窗口亮回来
    if !crate::ocr::start(hwnd, WM_APP_OCR, screen) {
        on_ocr(None);
    }
}

fn on_ocr(result: Option<Result<String, String>>) {
    match result {
        // 取消了框选: 原来开着窗口的话亮回来
        None => {
            if with(|s| s.reshow) == Some(true) {
                show_popup(false);
            }
        }
        Some(Ok(text)) => open_text(&merge_lines(&text)),
        Some(Err(e)) => ocr_failed(e),
    }
}

/// 把一段文字放进原文框, 亮出窗口, 直接翻 (截图翻译的结果; 换行是 '\n')
pub fn open_text(text: &str) {
    set_text(item(IDC_IN), &text.replace('\n', "\r\n"));
    show_popup(false);
    send(item(IDC_IN), EM_SETSEL, usize::MAX, 0); // 这回是来看的, 不要全选的那片蓝
    translate();
}

/// 设置窗口关掉了: 它是从翻译窗口点开的, 就把翻译窗口亮回来 (从托盘打开的不管)
pub fn settings_closed() {
    if with(|s| std::mem::take(&mut s.reshow_after_settings)) == Some(true) {
        show_popup(false);
    }
}

/// 截图翻译没成 (没认出字 / 翻译出错): 亮出窗口, 原因写在译文框里
pub fn ocr_failed(e: String) {
    with(|s| s.seq += 1); // 作废还在路上的翻译, 免得它盖掉这条提示
    show_popup(false);
    set_text(item(IDC_OUT), &format!("⚠ {e}"));
}

// ───────────── 托盘 ─────────────

fn tray(add: bool) {
    let Some(hwnd) = main_hwnd() else { return };
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let mut nid = NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP, uCallbackMessage: WM_APP_TRAY, hIcon: app_icon(hinst, true), ..Default::default() };
        let tip = wide(NAME);
        nid.szTip[..tip.len()].copy_from_slice(&tip);
        let _ = Shell_NotifyIconW(if add { NIM_ADD } else { NIM_DELETE }, &nid);
    }
}

fn tray_menu(hwnd: HWND) {
    let cfg = config::get();
    let label = |name: &str, hk: config::Hotkey| if hk & 0xFF == 0 { name.to_string() } else { format!("{name}\t{}", hotkey_text(hk)) };
    let (a, b, c) = (label("翻译窗口", cfg.hotkey), label("截图翻译", cfg.ocr_hotkey), label("屏幕翻译", cfg.screen_hotkey));
    let items = [(1, a.as_str(), true), (2, b.as_str(), true), (5, c.as_str(), true), (0, "", true), (3, "设置…", true), (0, "", true), (4, "退出", true)];
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
        // 不先拿到前台的话, 点菜单外面菜单不会收起
        let _ = SetForegroundWindow(hwnd);
    }
    match popup_menu(hwnd, rect(pt.x, pt.y, pt.x, pt.y), false, &items, 0) {
        1 => show_popup(false),
        2 => start_ocr(false),
        5 => start_ocr(true),
        3 => crate::settings::open(),
        4 => unsafe {
            let _ = DestroyWindow(hwnd);
        },
        _ => {}
    }
}

// ───────────── 建窗口 ─────────────

unsafe fn child(parent: HWND, class: PCWSTR, text: &str, style: u32, ex: WINDOW_EX_STYLE, id: i32, font: HFONT) -> HWND {
    let wtext = wide(text);
    let hinst: HINSTANCE = unsafe { GetModuleHandleW(None) }.unwrap_or_default().into();
    let h = unsafe { CreateWindowExW(ex, class, PCWSTR(wtext.as_ptr()), WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | style), 0, 0, 0, 0, Some(parent), Some(HMENU(id as usize as *mut c_void)), Some(hinst), None) }.unwrap_or_default();
    send(h, WM_SETFONT, font.0 as usize, 1);
    h
}

/// 第一次用: 放在主屏工作区中间
fn default_rect(th: i32) -> [i32; 4] {
    let mut work = RECT::default();
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut work as *mut RECT as *mut c_void), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    let (w, h) = (th * 34, th * 24);
    [(work.left + work.right - w) / 2, (work.top + work.bottom - h) / 2, w, h]
}

/// 上次的位置还在某块屏幕上就搬过去。存的是 rcNormalPosition (工作区坐标), 所以也用 SetWindowPlacement 放回去
fn restore_placement(hwnd: HWND) {
    let [x, y, w, h] = config::get().window;
    let rc = rect(x, y, x + w, y + h);
    if w <= 0 || h <= 0 || unsafe { MonitorFromRect(&rc, MONITOR_DEFAULTTONULL) }.is_invalid() {
        return;
    }
    let wp = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, showCmd: SW_HIDE.0 as u32, rcNormalPosition: rc, ..Default::default() };
    unsafe {
        let _ = SetWindowPlacement(hwnd, &wp);
    }
}

/// 建窗口、托盘、快捷键, 然后跑消息循环, 直到退出。show = 一开始就把翻译窗口亮出来
pub fn run_app(show: bool) {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        let (pal, dark) = theme();
        set_app_dark_mode(dark);
        let fonts = Fonts::new();
        let th = fonts.th;
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        // CS_HREDRAW | CS_VREDRAW: 文本框的边框是自己画的, 改窗口大小时要整个重画, 不然旧位置留残影
        RegisterClassW(&WNDCLASSW { style: CS_HREDRAW | CS_VREDRAW, lpfnWndProc: Some(proc), hInstance: hinst, hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), lpszClassName: CLS, ..Default::default() });
        // 挂在一个看不见的窗口名下: 这样翻译窗口不占任务栏
        let owner = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), None, WS_POPUP, 0, 0, 0, 0, None, None, Some(hinst), None).unwrap_or_default();
        let [x, y, w, h] = default_rect(th);
        // WS_MAXIMIZEBOX: 翻长文时能放大 (双击标题栏也行)
        let Ok(hwnd) = CreateWindowExW(WS_EX_TOPMOST, CLS, w!("ObTrans"), WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME | WS_MAXIMIZEBOX | WS_CLIPCHILDREN, x, y, w, h, Some(owner), None, Some(hinst), None) else { return };
        restore_placement(hwnd);

        // 关掉显示 / 隐藏的渐变动画: 弹出来不拖泥带水; 更要紧的是截图翻译前藏窗口要立刻消失,
        // 不然 200 毫秒后冻结画面时它还在淡出, 半透明的残影会被一起截进去认成字 (实测)
        let off: i32 = 1;
        let _ = windows::Win32::Graphics::Dwm::DwmSetWindowAttribute(hwnd, windows::Win32::Graphics::Dwm::DWMWA_TRANSITIONS_FORCEDISABLED, &off as *const i32 as *const c_void, 4);

        let edit = ES_MULTILINE as u32 | ES_AUTOVSCROLL as u32 | WS_VSCROLL.0 | WS_TABSTOP.0;
        let size = config::get().font_size;
        let text_font = text_font(size);
        let input = child(hwnd, w!("EDIT"), "", edit, WINDOW_EX_STYLE(0), IDC_IN, text_font);
        child(hwnd, w!("BUTTON"), G_SPEAK, WS_TABSTOP.0, WINDOW_EX_STYLE(0), IDC_SPEAK_IN, fonts.icon);
        child(hwnd, w!("BUTTON"), G_CAMERA, WS_TABSTOP.0, WINDOW_EX_STYLE(0), IDC_OCR, fonts.icon);
        // 方向和引擎都是「按钮 + 弹出菜单」, 不用下拉框: 跟旁边的按钮一样高、一样的样子 (下拉框的高度由字体定, 对不齐)
        let dir = child(hwnd, w!("BUTTON"), &dir_text(""), WS_TABSTOP.0, WINDOW_EX_STYLE(0), IDC_DIR, fonts.body);
        let engine = child(hwnd, w!("BUTTON"), "Google", WS_TABSTOP.0, WINDOW_EX_STYLE(0), IDC_ENGINE, fonts.body);
        for b in [dir, engine] {
            add_dropdown_arrow(b, th, pal.dim);
        }
        child(hwnd, w!("BUTTON"), "翻译", BS_DEFPUSHBUTTON as u32 | WS_TABSTOP.0, WINDOW_EX_STYLE(0), IDC_GO, fonts.body);
        let output = child(hwnd, w!("EDIT"), "", edit | ES_READONLY as u32, WINDOW_EX_STYLE(0), IDC_OUT, text_font);
        child(hwnd, w!("BUTTON"), G_SPEAK, WS_TABSTOP.0, WINDOW_EX_STYLE(0), IDC_SPEAK_OUT, fonts.icon);
        child(hwnd, w!("BUTTON"), G_COPY, WS_TABSTOP.0, WINDOW_EX_STYLE(0), IDC_COPY, fonts.icon);
        child(hwnd, w!("BUTTON"), G_SETTINGS, WS_TABSTOP.0, WINDOW_EX_STYLE(0), IDC_SETTINGS, fonts.icon);
        for (e, is_input) in [(input, 1usize), (output, 0)] {
            send(e, EM_SETLIMITTEXT, 0, 0); // 默认只让输入 3 万字, 放开
            let _ = SetWindowSubclass(e, Some(edit_proc), 1, is_input);
        }
        obui::cue::set(input, "输入要翻译的文字，按 Enter 翻译（Shift+Enter 换行）");
        // 原文框右上角的 ✕: 有字才出现, 点了清空原文 (译文跟着清, 见 EN_CHANGE)
        obui::search_edit::attach(input);

        STATE.with(|s| *s.borrow_mut() = Some(State { hwnd, fonts, text_font: (text_font, size), pal, seq: 0, from: Lang::En, result: String::new(), engines: Vec::new(), hotkey_ok: [true; 3], reshow: false, reshow_after_settings: false, grab_seq: 0, grabbing: false, last_copy: None, split: config::get().split, band: (0, 0), boxes: 0, drag: None, min_w: 0, tip: HWND::default(), engine_label: String::new() }));
        tooltips(hwnd);
        dress(hwnd, dark, pal.card, pal.fg);
        if dark {
            // dress 给文本框套的主题滚动条还是白的; 换成这个滚动条才跟着变暗
            obui::win::dark_theme(input, true);
            obui::win::dark_theme(output, true);
        }
        // 有所有者的窗口 dress 不给挂图标, 自己挂 (标题栏左上角)
        send(hwnd, WM_SETICON, ICON_SMALL as usize, app_icon(hinst, true).0 as isize);
        layout(hwnd);
        fill_engines();
        register_hotkeys();
        // 剪贴板一变就来 WM_CLIPBOARDUPDATE (记下是谁、什么时候写的, 见 State::last_copy)
        let _ = windows::Win32::System::DataExchange::AddClipboardFormatListener(hwnd);
        tray(true);
        if show {
            show_popup(false);
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            // IsDialogMessage: Tab 在控件之间走、Esc = IDCANCEL、Enter = 默认按钮
            if crate::settings::is_dialog_message(&msg) || IsDialogMessageW(hwnd, &msg).as_bool() {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// 图标按钮上没有字, 鼠标停上去要有说明
fn tooltips(hwnd: HWND) {
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let Ok(tip) = CreateWindowExW(WS_EX_TOPMOST, TOOLTIPS_CLASSW, None, WINDOW_STYLE(WS_POPUP.0 | TTS_ALWAYSTIP | TTS_NOPREFIX), 0, 0, 0, 0, Some(hwnd), None, Some(hinst), None) else { return };
        with(|s| s.tip = tip);
        let tools = [(IDC_SPEAK_IN, "朗读原文"), (IDC_OCR, "截图翻译"), (IDC_DIR, "翻译方向"), (IDC_ENGINE, "翻译引擎"), (IDC_SPEAK_OUT, "朗读译文"), (IDC_COPY, "复制译文"), (IDC_SETTINGS, "设置")].map(|(id, t)| (GetDlgItem(Some(hwnd), id).unwrap_or_default(), t));
        // 原文框里的 ✕ 是原文框的子窗口 (控件号 1)
        let clear = GetDlgItem(GetDlgItem(Some(hwnd), IDC_IN).ok(), 1).unwrap_or_default();
        for (h, text) in tools.into_iter().chain([(clear, "清空")]) {
            let mut wtext = wide(text);
            let ti = TTTOOLINFOW { cbSize: std::mem::size_of::<TTTOOLINFOW>() as u32, uFlags: TTF_IDISHWND | TTF_SUBCLASS, hwnd, uId: h.0 as usize, lpszText: windows::core::PWSTR(wtext.as_mut_ptr()), ..Default::default() };
            send(tip, TTM_ADDTOOLW, 0, &ti as *const TTTOOLINFOW as isize);
        }
    }
}

/// 排版。尺寸全按字高算, 不写死像素:
/// ```text
/// [ 原文                                  ]
/// [读][截图]   [自动：英 → 中 ⌄][引擎 ⌄][翻译]   ← 这一行的空白处上下拖 = 调两个框的高度
/// [ 译文                                  ]
/// [读][复制]                         [设置]
/// ```
fn layout(hwnd: HWND) {
    let Some((th, body, split, engines)) = with(|s| (s.fonts.th, s.fonts.body, s.split, s.engines.clone())) else { return };
    let rc = client_rect(hwnd);
    let (pad, gap, row) = (th * 2 / 3, th / 3, th * 7 / 4);
    let w = rc.right - pad * 2;
    let boxes = (rc.bottom - pad * 2 - row * 2 - gap * 3).max(th * 4);
    let in_h = ((boxes as f32 * split) as i32).clamp(min_box(th, boxes), boxes - min_box(th, boxes));
    with(|s| {
        s.band = (pad + in_h, pad + in_h + gap * 2 + row);
        s.boxes = boxes;
    });
    let at = |id: i32, x: i32, y: i32, w: i32, h: i32| move_window(unsafe { GetDlgItem(Some(hwnd), id) }.unwrap_or_default(), x, y, w, h);
    // 文本框: 四周让出 1px 给自己画的边框 (见 WM_ERASEBKGND), 字离边留一点空
    let text_box = |id: i32, y: i32, h: i32| {
        at(id, pad + 1, y + 1, w - 2, h - 2);
        let e = unsafe { GetDlgItem(Some(hwnd), id) }.unwrap_or_default();
        let c = client_rect(e);
        // 右边再给原文框里的 ✕ 让出地方 (译文框没挂, 是 0), 长文字不钻到它底下
        let inner = rect(th / 3, th / 5, c.right - th / 4 - obui::search_edit::reserved_right(e), c.bottom - th / 5);
        send(e, EM_SETRECT, 0, &inner as *const RECT as isize);
    };
    let mut y = pad;
    text_box(IDC_IN, y, in_h);
    y += in_h + gap;
    at(IDC_SPEAK_IN, pad, y, row, row);
    at(IDC_OCR, pad + row + gap, y, row, row);
    let go_w = text_width(body, "翻译") + th * 2;
    // 带小箭头的两个按钮: 字 + 箭头 + 两边留白。宽度按最长的那种字定死, 换方向 / 换引擎时按钮不跟着伸缩。
    // 引擎按钮最宽 9 个字高, 名字再长就截短 (气泡里给全名): 不然一个长名字就把整排撑得很宽, 窗口没法缩小
    let arrow = th * 2;
    let dir_w = text_width(body, "自动：英 → 中") + arrow + th;
    let engine_w = (engines.iter().map(|(_, n)| text_width(body, n)).max().unwrap_or(0) + arrow + th).clamp(th * 6, th * 9);
    let current = config::get().engine;
    let full = engines.iter().find(|(id, _)| *id == current).map_or("Google", |(_, n)| n.as_str());
    let label = ellipsize(body, full, engine_w - arrow - th);
    if let Some((tip, true)) = with(|s| (s.tip, std::mem::replace(&mut s.engine_label, label.clone()) != label)) {
        set_text(item(IDC_ENGINE), &label);
        let mut wtext = wide(&if label == full { "翻译引擎".to_string() } else { format!("翻译引擎：{full}") });
        let ti = TTTOOLINFOW { cbSize: std::mem::size_of::<TTTOOLINFOW>() as u32, hwnd, uId: item(IDC_ENGINE).0 as usize, lpszText: windows::core::PWSTR(wtext.as_mut_ptr()), ..Default::default() };
        send(tip, TTM_UPDATETIPTEXTW, 0, &ti as *const TTTOOLINFOW as isize);
    }
    // 这一排 (左边两个图标 + 至少一个字高的空 + 右边三个按钮) 刚好排得下的宽度 = 窗口最窄的宽度
    with(|s| s.min_w = pad + row + gap + row + th + dir_w + gap + engine_w + gap + go_w + pad);
    let mut x = rc.right - pad - go_w;
    at(IDC_GO, x, y, go_w, row);
    x -= gap + engine_w;
    at(IDC_ENGINE, x, y, engine_w, row);
    x -= gap + dir_w;
    at(IDC_DIR, x, y, dir_w, row);
    y += row + gap;
    text_box(IDC_OUT, y, boxes - in_h);
    y += boxes - in_h + gap;
    at(IDC_SPEAK_OUT, pad, y, row, row);
    at(IDC_COPY, pad + row + gap, y, row, row);
    at(IDC_SETTINGS, rc.right - pad - row, y, row, row);
}

/// 原文、译文框的字体: 系统消息字体换个字号 (不合理的值夹到能选的范围里)
fn text_font(pt: u32) -> HFONT {
    let pt = pt.clamp(config::FONT_SIZES[0], config::FONT_SIZES[config::FONT_SIZES.len() - 1]);
    obui::card::msg_font(pt as i32 * 10, 400)
}

/// 设置里改了字号: 两个框换上新字体 (没改就什么都不做)
fn apply_font_size(hwnd: HWND) {
    let size = config::get().font_size;
    let Some(old) = with(|s| s.text_font).filter(|(_, now)| *now != size) else { return };
    let font = text_font(size);
    with(|s| s.text_font = (font, size));
    for id in [IDC_IN, IDC_OUT] {
        send(item(id), WM_SETFONT, font.0 as usize, 1);
    }
    unsafe {
        let _ = DeleteObject(old.0.into());
    }
    // 换字体会把文字区域重置成整个框: 重新排一次, 让出边距和 ✕ 的地方
    layout(hwnd);
}

/// 拖的时候每个框至少留这么高 (三行字左右); 窗口太矮放不下就对半分
fn min_box(th: i32, boxes: i32) -> i32 {
    (th * 3).min(boxes / 2)
}

/// 鼠标在不在两个框中间那条上 (客户区坐标)
fn in_band(y: i32) -> bool {
    with(|s| y >= s.band.0 && y < s.band.1) == Some(true)
}

/// 拖完了 (松手, 或者鼠标被别的抢走): 记住比例
fn end_drag() {
    if let Some(split) = with(|s| s.drag.take().map(|_| s.split)).flatten() {
        config::update(|c| c.split = split);
    }
}

/// 两个文本框的按键: Enter 翻译 / Shift+Enter 换行 / Esc 收起 / Tab 去下一个控件 / Ctrl+A 全选。
/// (多行文本框自己会把 Tab、Enter 全吃掉当成输入, 得接过来)
unsafe extern "system" fn edit_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, is_input: usize) -> LRESULT {
    let down = |vk: VIRTUAL_KEY| unsafe { GetKeyState(vk.0 as i32) } < 0;
    let parent = unsafe { GetParent(h) }.unwrap_or_default();
    match msg {
        WM_GETDLGCODE => return LRESULT(unsafe { DefSubclassProc(h, msg, wp, lp) }.0 | DLGC_WANTALLKEYS as isize),
        WM_KEYDOWN => match VIRTUAL_KEY(wp.0 as u16) {
            VK_RETURN if is_input == 1 => {
                if down(VK_SHIFT) || down(VK_CONTROL) {
                    send(h, EM_REPLACESEL, 1, w!("\r\n").as_ptr() as isize);
                } else {
                    send(parent, WM_COMMAND, IDC_GO as usize, 0);
                }
                return LRESULT(0);
            }
            VK_ESCAPE => {
                send(parent, WM_COMMAND, IDC_HIDE as usize, 0);
                return LRESULT(0);
            }
            VK_TAB => {
                if let Ok(next) = unsafe { GetNextDlgTabItem(parent, Some(h), down(VK_SHIFT)) } {
                    unsafe {
                        let _ = SetFocus(Some(next));
                    }
                }
                return LRESULT(0);
            }
            VK_A if down(VK_CONTROL) => {
                send(h, EM_SETSEL, 0, -1);
                return LRESULT(0);
            }
            _ => {}
        },
        // 上面那些键带出来的字符 (回车、换行、Tab、Esc、Ctrl+A) 不要进文本框
        WM_CHAR if matches!(wp.0, 0x0D | 0x0A | 0x09 | 0x1B | 0x01) => return LRESULT(0),
        _ => {}
    }
    unsafe { DefSubclassProc(h, msg, wp, lp) }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    thread_local! { static TASKBAR_CREATED: u32 = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) }; }
    match msg {
        WM_COMMAND => {
            let (id, code) = (loword(wp.0 as isize), (wp.0 >> 16) as u32 & 0xFFFF);
            match id {
                IDC_GO => translate(),
                IDC_HIDE => hide_popup(),
                IDC_IN if code == EN_CHANGE => {
                    let text = get_text(item(IDC_IN));
                    // 自动判断时, 方向按钮跟着显示这段原文的判断结果
                    set_text(item(IDC_DIR), &dir_text(&text));
                    // 原文清空了 (点了 ✕, 或者自己删光了): 译文跟着清, 还在路上的翻译作废
                    if text.trim().is_empty() {
                        with(|s| {
                            s.seq += 1;
                            s.result.clear();
                        });
                        crate::tts::stop();
                        set_text(item(IDC_OUT), "");
                    }
                }
                IDC_DIR => pick_direction(hwnd),
                IDC_ENGINE => pick_engine(hwnd),
                IDC_SPEAK_IN => {
                    let text = get_text(item(IDC_IN));
                    if !text.trim().is_empty() {
                        let lang = config::get().forced_lang().unwrap_or_else(|| detect(&text));
                        crate::tts::toggle(&text, lang);
                    }
                }
                IDC_SPEAK_OUT => {
                    if let Some((text, lang)) = with(|s| (s.result.clone(), s.from.other())).filter(|(t, _)| !t.is_empty()) {
                        crate::tts::toggle(&text, lang);
                    }
                }
                IDC_COPY => {
                    // 让文本框自己复制 (全选 → 复制 → 取消选择), 不用自己碰剪贴板
                    let out = item(IDC_OUT);
                    send(out, EM_SETSEL, 0, -1);
                    send(out, WM_COPY, 0, 0);
                    send(out, EM_SETSEL, usize::MAX, 0);
                    // 按钮变成勾, COPIED_MS 后变回来
                    set_text(item(IDC_COPY), G_DONE);
                    unsafe { SetTimer(Some(hwnd), TIMER_COPIED, crate::COPIED_MS, None) };
                }
                IDC_OCR => start_ocr(false),
                IDC_SETTINGS => {
                    hide_popup(); // 翻译窗口是置顶的, 不收起会盖住设置窗口
                    with(|s| s.reshow_after_settings = true); // 设置关掉后再亮回来
                    crate::settings::open();
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_HOTKEY => {
            match wp.0 as i32 {
                HK_POPUP => on_popup_hotkey(hwnd),
                HK_OCR => start_ocr(false),
                HK_SCREEN => start_ocr(true),
                _ => {}
            }
            LRESULT(0)
        }
        WM_TIMER => {
            unsafe {
                let _ = KillTimer(Some(hwnd), wp.0);
            }
            match wp.0 {
                TIMER_OCR => begin_capture(hwnd, false),
                TIMER_SCREEN => begin_capture(hwnd, true),
                TIMER_COPIED => set_text(item(IDC_COPY), G_COPY),
                TIMER_GRAB => on_selection(None, crate::selection::Grabbed::Nothing),
                _ => {}
            }
            LRESULT(0)
        }
        WM_APP_DONE => {
            let result = unsafe { Box::from_raw(lp.0 as *mut Result<Translation, String>) };
            on_translated(wp.0, *result);
            LRESULT(0)
        }
        WM_APP_OCR => {
            on_ocr((lp.0 != 0).then(|| *unsafe { Box::from_raw(lp.0 as *mut Result<String, String>) }));
            LRESULT(0)
        }
        WM_APP_SELECTION => {
            let got = *unsafe { Box::from_raw(lp.0 as *mut crate::selection::Grabbed) };
            on_selection(Some(wp.0), got);
            LRESULT(0)
        }
        WM_APP_SHOW => {
            show_popup(false);
            LRESULT(0)
        }
        WM_APP_CONFIG => {
            apply_font_size(hwnd);
            fill_engines();
            register_hotkeys();
            LRESULT(0)
        }
        WM_CLIPBOARDUPDATE => {
            use windows::Win32::System::DataExchange::{GetClipboardOwner, GetClipboardSequenceNumber};
            let mut owner = 0u32;
            unsafe {
                if let Ok(w) = GetClipboardOwner() {
                    GetWindowThreadProcessId(w, Some(&mut owner));
                }
            }
            // 我们自己写的 (取选区后把剪贴板放回去) 不算, 而且它说明前面那次复制已经用过了
            let record = (owner != 0 && owner != std::process::id()).then(|| (std::time::Instant::now(), owner, unsafe { GetClipboardSequenceNumber() }));
            with(|s| s.last_copy = record);
            LRESULT(0)
        }
        WM_APP_TRAY => {
            match lp.0 as u32 & 0xFFFF {
                WM_LBUTTONUP => show_popup(false),
                WM_RBUTTONUP => tray_menu(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        WM_SIZE => {
            layout(hwnd);
            LRESULT(0)
        }
        // ── 拖中间那条调两个框的高度 (按钮是子窗口, 鼠标在按钮上时消息不到这里) ──
        WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT && wp.0 == hwnd.0 as usize => {
            let mut pt = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut pt);
                let _ = ScreenToClient(hwnd, &mut pt);
            }
            if in_band(pt.y) {
                unsafe { SetCursor(LoadCursorW(None, IDC_SIZENS).ok()) };
                return LRESULT(1);
            }
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        WM_LBUTTONDOWN => {
            let y = (lp.0 >> 16) as i16 as i32;
            if in_band(y) {
                with(|s| s.drag = Some((y, s.split)));
                unsafe { SetCapture(hwnd) };
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let y = (lp.0 >> 16) as i16 as i32;
            let moved = with(|s| {
                let (y0, split0) = s.drag?;
                let boxes = s.boxes.max(1);
                let lo = min_box(s.fonts.th, boxes) as f32 / boxes as f32;
                s.split = (split0 + (y - y0) as f32 / boxes as f32).clamp(lo, 1.0 - lo);
                Some(())
            })
            .flatten();
            if moved.is_some() {
                layout(hwnd);
                // 文本框外面那圈线是自己画的, 挪了之后旧位置要擦掉
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, true);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            end_drag();
            unsafe {
                let _ = ReleaseCapture();
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            end_drag();
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            if let Some((th, min_w)) = with(|s| (s.fonts.th, s.min_w)) {
                // min_w 是客户区的宽度, 这里要的是整个窗口的: 加上边框
                let (mut wr, cr) = (RECT::default(), client_rect(hwnd));
                unsafe {
                    let _ = GetWindowRect(hwnd, &mut wr);
                }
                let frame = (wr.right - wr.left) - cr.right;
                let mmi = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
                mmi.ptMinTrackSize = POINT { x: (min_w + frame).max(th * 24), y: th * 16 };
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => {
            if let Some((bg, line)) = with(|s| (s.pal.win, s.pal.line)) {
                let hdc = HDC(wp.0 as *mut _);
                fill(hdc, &client_rect(hwnd), bg);
                // 两个文本框外面一圈细线 (系统的凹边在深色下是一圈刺眼的白)
                for id in [IDC_IN, IDC_OUT] {
                    let mut r = RECT::default();
                    unsafe {
                        let _ = GetWindowRect(item(id), &mut r);
                        MapWindowPoints(None, Some(hwnd), std::slice::from_raw_parts_mut(&mut r as *mut RECT as *mut POINT, 2));
                        FrameRect(hdc, &rect(r.left - 1, r.top - 1, r.right + 1, r.bottom + 1), ctl_brush(line));
                    }
                }
            }
            LRESULT(1)
        }
        // 文本框 (只读的那个走 STATIC)、下拉的列表: 卡片色的底; 按钮四角露出来的地方: 窗口底色
        WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC | WM_CTLCOLORLISTBOX | WM_CTLCOLORBTN => {
            let Some((fg, card, win)) = with(|s| (s.pal.fg, s.pal.card, s.pal.win)) else { return unsafe { DefWindowProcW(hwnd, msg, wp, lp) } };
            let bg = if msg == WM_CTLCOLORBTN { win } else { card };
            unsafe {
                SetTextColor(HDC(wp.0 as *mut _), fg);
                SetBkColor(HDC(wp.0 as *mut _), bg);
            }
            LRESULT(ctl_brush(bg).0 as isize)
        }
        // 点 × 只是收起, 托盘里还在
        WM_CLOSE => {
            hide_popup();
            LRESULT(0)
        }
        WM_DESTROY => {
            tray(false);
            crate::tts::stop();
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        // 资源管理器重启后托盘图标没了, 重新加回去
        _ if msg == TASKBAR_CREATED.with(|m| *m) => {
            tray(true);
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}
