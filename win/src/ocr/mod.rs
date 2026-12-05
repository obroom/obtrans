//! 截图 OCR: 冻结屏幕 → 拖框选一块 → 后台识别 → 把文字投回给主窗口, 或者交给 [`crate::inplace`] 把译文画回屏幕。
//!
//! 框选窗口改自 hotkit 的 `window/ocr_capture.rs` (交互同系统截图工具: Esc / 右键取消),
//! 区别只在出口: 那边写剪贴板 + 提示, 这边 `PostMessageW(target, done_msg, 0, Box<Result<String, String>>)`。
//! 引擎优先 OneOCR (截图工具自带的那个, 中英混排最准), 没有就退回系统的 WinRT OCR。

mod oneocr;
mod winrt;

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};

use obtrans_core::OcrLine;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const OVERLAY_CLASS: PCWSTR = w!("ObTransOcrOverlay");
static CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);
/// 后台识别还没结束: 这期间再触发就忽略
static OCR_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

/// 快照压暗的程度 (AlphaBlend 的常量 alpha): 140/255 ≈ 55% 亮度
const DIM_ALPHA: u8 = 140;
/// 选区宽或高小于这么多像素算误触, 直接取消
const MIN_SELECTION: i32 = 8;
/// 选区边框: 橙色, 亮底暗底上都看得清 (COLORREF 是 0x00BBGGRR)
const BORDER_COLOR: COLORREF = COLORREF(0x0000A5FF);

struct Capture {
    /// 整个虚拟桌面的原图 (建窗口之前拍的, 所以不含框选窗口自己)
    snapshot: HBITMAP,
    /// 压暗的副本 (只算一次)
    dimmed: HBITMAP,
    /// 重画用的后备位图: 建一次一直用 (双 4K 屏有 60 多 MB, 拖动时每帧新建会卡)
    buf: HBITMAP,
    size: (i32, i32),
    /// 快照左上角在屏幕上的位置 (虚拟桌面的原点, 可以是负的)
    origin: (i32, i32),
    /// 译文画回屏幕上 (不投给主窗口)
    inplace: bool,
    /// 拖动中的 (起点, 当前点), 客户区坐标
    drag: Option<(POINT, POINT)>,
    /// 上一帧画过的选区 (含边框), 用来算要重画哪一块
    last_sel: Option<RECT>,
    /// 识别完把结果投给谁
    target: (isize, u32),
    /// 已经交给后台去认了 (没交就关窗口 = 取消, 要告诉主窗口一声)
    submitted: bool,
}

thread_local! {
    /// Some = 框选窗口正开着 (也用来挡重复触发)
    static STATE: RefCell<Option<Capture>> = const { RefCell::new(None) };
}

/// 开始框选。识别完 (或没认出字) 给 target 投一条 done_msg, lParam 是 `Box<Result<String, String>>` 的裸指针,
/// 收的人负责 `Box::from_raw`; 取消框选投的 lParam 是 0。返回 false = 正忙或截屏失败, 没开始 (这时什么都不投)。
/// inplace = 框完不投给 target, 交给 [`crate::inplace`] 在原地显示译文 (取消还是会投那条 0)
pub fn start(target: HWND, done_msg: u32, inplace: bool) -> bool {
    if STATE.with(|s| s.borrow().is_some()) || OCR_IN_FLIGHT.load(Ordering::Acquire) {
        return false;
    }
    let (x, y, w, h) = unsafe { (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN), GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN)) };
    if w <= 0 || h <= 0 {
        return false;
    }
    let Some(snapshot) = capture_screen(x, y, w, h) else { return false };
    let Some(dimmed) = make_dimmed(snapshot, w, h) else {
        unsafe {
            let _ = DeleteObject(snapshot.into());
        }
        return false;
    };
    let buf = unsafe {
        let screen_dc = GetDC(None);
        let b = CreateCompatibleBitmap(screen_dc, w, h);
        let _ = ReleaseDC(None, screen_dc);
        b
    };
    STATE.with(|s| *s.borrow_mut() = Some(Capture { snapshot, dimmed, buf, size: (w, h), origin: (x, y), inplace, drag: None, last_sel: None, target: (target.0 as isize, done_msg), submitted: false }));

    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        if !CLASS_REGISTERED.swap(true, Ordering::AcqRel) {
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(overlay_proc),
                hInstance: hinst,
                hCursor: LoadCursorW(None, IDC_CROSS).unwrap_or_default(),
                lpszClassName: OVERLAY_CLASS,
                ..Default::default()
            });
        }
        // 不透明的全屏窗口, 画面是我们自己贴的快照
        let Ok(overlay) = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW, OVERLAY_CLASS, w!("ObTrans OCR"), WS_POPUP | WS_VISIBLE, x, y, w, h, None, None, Some(hinst), None) else {
            free_state();
            return false;
        };
        // Esc 要键盘焦点; 从全局快捷键进来时进程不一定有前台权, 得用强制的那个
        crate::app::force_foreground(overlay);
        let _ = SetFocus(Some(overlay));
    }
    true
}

fn free_state() {
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().take() {
            unsafe {
                let _ = DeleteObject(st.snapshot.into());
                let _ = DeleteObject(st.dimmed.into());
                let _ = DeleteObject(st.buf.into());
                // 取消了 (Esc / 右键 / 框得太小 / 切走了): 投一条空的, 主窗口好把自己亮回来
                if !st.submitted {
                    let _ = PostMessageW(Some(HWND(st.target.0 as *mut _)), st.target.1, WPARAM(0), LPARAM(0));
                }
            }
        }
    });
}

/// lParam → 客户区坐标 (带符号: SetCapture 之后可以是负的)
fn point_of(lp: LPARAM) -> POINT {
    POINT { x: (lp.0 & 0xFFFF) as u16 as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as u16 as i16 as i32 }
}

/// 起点终点 → 矩形 (哪个方向拖都行), 夹在快照范围里
fn normalize(a: POINT, b: POINT, w: i32, h: i32) -> RECT {
    RECT { left: a.x.min(b.x).clamp(0, w), top: a.y.min(b.y).clamp(0, h), right: a.x.max(b.x).clamp(0, w), bottom: a.y.max(b.y).clamp(0, h) }
}

unsafe extern "system" fn overlay_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let close = || unsafe {
        let _ = DestroyWindow(hwnd);
    };
    match msg {
        WM_LBUTTONDOWN => {
            let pt = point_of(lp);
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    st.drag = Some((pt, pt));
                }
            });
            unsafe { SetCapture(hwnd) };
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            // 只重画新旧选区合起来的那一块 (边框画在选区外 1px、线宽 2px, 多留 1px)
            let dirty = STATE.with(|s| {
                let mut b = s.borrow_mut();
                let st = b.as_mut()?;
                let (w, h) = st.size;
                let (a, cur) = st.drag.as_mut()?;
                *cur = point_of(lp);
                let r = normalize(*a, *cur, w, h);
                let grown = RECT { left: r.left - 3, top: r.top - 3, right: r.right + 3, bottom: r.bottom + 3 };
                let union = match st.last_sel {
                    Some(p) => RECT { left: p.left.min(grown.left), top: p.top.min(grown.top), right: p.right.max(grown.right), bottom: p.bottom.max(grown.bottom) },
                    None => grown,
                };
                st.last_sel = Some(grown);
                Some(union)
            });
            if let Some(rc) = dirty {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), Some(&rc), false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            unsafe {
                let _ = ReleaseCapture();
            }
            // 没有对应的按下 (在别处按着左键时弹出来的): 不理, 不然窗口一出来就被关掉
            if STATE.with(|s| s.borrow().as_ref().is_none_or(|st| st.drag.is_none())) {
                return LRESULT(0);
            }
            let job = STATE.with(|s| {
                let mut b = s.borrow_mut();
                let st = b.as_mut()?;
                let (a, c) = st.drag.take()?;
                let r = normalize(a, c, st.size.0, st.size.1);
                if r.right - r.left < MIN_SELECTION || r.bottom - r.top < MIN_SELECTION {
                    return None;
                }
                let px = extract_region(st, r, true)?;
                // 原地显示要一份原样的 (不垫白边不缩小), 拿来当底图; 它在屏幕上的位置也记下
                let shown = if st.inplace { Some((extract_region(st, r, false)?, POINT { x: st.origin.0 + r.left, y: st.origin.1 + r.top })) } else { None };
                st.submitted = true;
                Some((px, shown, st.target))
            });
            let Some((region, shown, (target, done_msg))) = job else {
                close();
                return LRESULT(0);
            };
            // 识别放后台; 标志要在起线程之前置上
            OCR_IN_FLIGHT.store(true, Ordering::Release);
            // 认完 (或者这个闭包没被调用就丢掉了) 把标志放下
            struct InFlight;
            impl Drop for InFlight {
                fn drop(&mut self) {
                    OCR_IN_FLIGHT.store(false, Ordering::Release);
                }
            }
            let flag = InFlight;
            let recognize = move || {
                let _flag = flag;
                recognize_in_child(&region)
            };
            match shown {
                // 先把结果窗口亮出来再关自己: 这时前台还是我们的, 它才拿得到焦点 (Esc、点别处关闭都靠焦点)。
                // 反过来的话, 自己一关前台就落到别的程序手里, 再想要回来系统不一定给 (实测)
                Some((raw, at)) => {
                    crate::inplace::show(at, raw.pixels, raw.w, raw.h, recognize);
                    close();
                }
                None => {
                    // 先关窗口: 桌面马上恢复
                    close();
                    std::thread::spawn(move || {
                        let result = Box::new(recognize().map(|lines| lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n")));
                        let ptr = Box::into_raw(result);
                        // 主窗口没了 (程序正在退出): 自己收回来, 不漏
                        if unsafe { PostMessageW(Some(HWND(target as *mut _)), done_msg, WPARAM(0), LPARAM(ptr as isize)) }.is_err() {
                            drop(unsafe { Box::from_raw(ptr) });
                        }
                    });
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            close();
            LRESULT(0)
        }
        WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 => {
            close();
            LRESULT(0)
        }
        // 切到别的程序: 当成取消 (不然一张冻住的假桌面留在屏幕上)
        WM_KILLFOCUS => {
            close();
            LRESULT(0)
        }
        WM_PAINT => {
            unsafe { paint(hwnd) };
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_DESTROY => {
            free_state();
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// 命令行参数: 以它启动的进程只做一次识别就退出 (见 [`recognize_in_child`])
pub const CHILD_ARG: &str = "--ocr-child";

/// 另起一个自己的进程去识别, 认完就退。
///
/// 为什么不在本进程里认: OneOCR 的模型有 58 MB, 加载后进程多占约 120 MB 而且放不掉 (实测);
/// 这个程序平时只占几 MB, 不能因为用过一次截图翻译就一直背着。每次重新加载模型约 0.5 秒, 截图翻译等得起。
///
/// 像素从子进程的标准输入送进去 (宽、高各 4 字节 + BGRA), 结果从标准输出拿回来; 退出码 0 = 认出的各行
/// (一行一条: `x\ty\t宽\t高\t文字`), 非 0 = 出错原因。返回的位置已经换算回选区里的像素 (去掉垫的白边和缩放)
fn recognize_in_child(region: &Region) -> Result<Vec<OcrLine>, String> {
    use std::io::Write;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    let fail = |e: std::io::Error| format!("文字识别没能启动: {e}");
    let exe = std::env::current_exe().map_err(fail)?;
    // CREATE_NO_WINDOW: 不闪黑框
    let mut child = Command::new(exe).arg(CHILD_ARG).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(0x0800_0000).spawn().map_err(fail)?;
    {
        let mut stdin = child.stdin.take().ok_or("文字识别没能启动")?;
        stdin.write_all(&region.w.to_le_bytes()).and_then(|_| stdin.write_all(&region.h.to_le_bytes())).and_then(|_| stdin.write_all(&region.pixels)).map_err(fail)?;
    } // 这里关掉标准输入, 子进程才知道读完了
    let out = child.wait_with_output().map_err(fail)?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    if out.status.success() {
        let (ox, oy, k) = (region.offset.0 as f32, region.offset.1 as f32, 1.0 / region.scale as f32);
        Ok(text
            .lines()
            .filter_map(|l| {
                let mut it = l.splitn(5, '\t');
                let mut num = || it.next()?.parse::<f32>().ok();
                let (x, y, w, h) = (num()?, num()?, num()?, num()?);
                Some(OcrLine { x: (x - ox) * k, y: (y - oy) * k, w: w * k, h: h * k, text: it.next()?.to_string() })
            })
            .collect())
    } else if text.is_empty() {
        Err("文字识别失败 (识别进程意外退出)".to_string())
    } else {
        Err(text)
    }
}

/// 子进程的全部工作: 读像素、识别、把结果写到标准输出。返回退出码
pub fn child_main() -> i32 {
    use std::io::{Read, Write};
    let mut input = Vec::new();
    if std::io::stdin().read_to_end(&mut input).is_err() || input.len() < 8 {
        return 2;
    }
    let (w, h) = (i32::from_le_bytes(input[0..4].try_into().unwrap()), i32::from_le_bytes(input[4..8].try_into().unwrap()));
    if w <= 0 || h <= 0 || input.len() - 8 != w as usize * h as usize * 4 {
        return 2;
    }
    let (code, text) = match recognize(&input[8..], w, h) {
        // 文字里的制表符和换行换成空格: 它们是这里的分隔符
        Ok(lines) => (0, lines.iter().map(|l| format!("{}\t{}\t{}\t{}\t{}\n", l.x, l.y, l.w, l.h, l.text.replace(['\t', '\r', '\n'], " "))).collect()),
        Err(e) => (1, e),
    };
    let _ = std::io::stdout().write_all(text.as_bytes());
    code
}

/// 就地识别 (子进程里调)。空的不会出现: 没认出字算 Err
fn recognize(pixels: &[u8], w: i32, h: i32) -> Result<Vec<OcrLine>, String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let lines = match oneocr::recognize_bgra(pixels, w, h) {
        Some(t) => {
            log::debug!("ocr: via oneocr");
            t
        }
        None => {
            log::debug!("ocr: via winrt");
            match winrt::recognize_bgra(pixels, w, h) {
                Ok(t) => t,
                Err(winrt::OcrError::NoLanguage) => return Err("系统里没有可用的 OCR 语言包。请在「设置 → 时间和语言 → 语言和区域」里给中文或英文装上「光学字符识别」".to_string()),
                Err(winrt::OcrError::Failed(e)) => return Err(format!("文字识别失败: {e}")),
            }
        }
    };
    if lines.iter().all(|l| l.text.trim().is_empty()) { Err("没有识别到文字".to_string()) } else { Ok(lines) }
}

/// 暗图打底 → 选区从原图贴回来 (挖亮) + 边框 → 一次贴到屏幕
unsafe fn paint(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
    STATE.with(|s| {
        let b = s.borrow();
        let Some(st) = b.as_ref() else { return };
        let (w, h) = st.size;
        unsafe {
            let buf_dc = CreateCompatibleDC(Some(hdc));
            let old_buf = SelectObject(buf_dc, st.buf.into());
            let src_dc = CreateCompatibleDC(Some(hdc));
            let old_src = SelectObject(src_dc, st.dimmed.into());
            let _ = BitBlt(buf_dc, 0, 0, w, h, Some(src_dc), 0, 0, SRCCOPY);
            if let Some((a, c)) = st.drag {
                let r = normalize(a, c, w, h);
                let (rw, rh) = (r.right - r.left, r.bottom - r.top);
                if rw > 0 && rh > 0 {
                    SelectObject(src_dc, st.snapshot.into());
                    let _ = BitBlt(buf_dc, r.left, r.top, rw, rh, Some(src_dc), r.left, r.top, SRCCOPY);
                }
                let pen = CreatePen(PS_SOLID, 2, BORDER_COLOR);
                let old_pen = SelectObject(buf_dc, pen.into());
                let old_brush = SelectObject(buf_dc, GetStockObject(NULL_BRUSH));
                let _ = Rectangle(buf_dc, r.left - 1, r.top - 1, r.right + 1, r.bottom + 1);
                SelectObject(buf_dc, old_pen);
                SelectObject(buf_dc, old_brush);
                let _ = DeleteObject(pen.into());
            }
            let _ = BitBlt(hdc, 0, 0, w, h, Some(buf_dc), 0, 0, SRCCOPY);
            SelectObject(src_dc, old_src);
            let _ = DeleteDC(src_dc);
            SelectObject(buf_dc, old_buf);
            let _ = DeleteDC(buf_dc);
        }
    });
    unsafe {
        let _ = EndPaint(hwnd, &ps);
    }
}

/// 屏幕上一块 (虚拟桌面坐标, 原点可以是负的) → 位图
fn capture_screen(x: i32, y: i32, w: i32, h: i32) -> Option<HBITMAP> {
    unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return None;
        }
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        let bitmap = CreateCompatibleBitmap(screen_dc, w, h);
        let ok = !bitmap.is_invalid() && {
            let old = SelectObject(mem_dc, bitmap.into());
            let ok = BitBlt(mem_dc, 0, 0, w, h, Some(screen_dc), x, y, SRCCOPY).is_ok();
            SelectObject(mem_dc, old);
            ok
        };
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);
        if !ok {
            let _ = DeleteObject(bitmap.into());
            return None;
        }
        Some(bitmap)
    }
}

/// 黑底上半透明贴一遍快照 = 压暗的副本
fn make_dimmed(snapshot: HBITMAP, w: i32, h: i32) -> Option<HBITMAP> {
    unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return None;
        }
        let dst_dc = CreateCompatibleDC(Some(screen_dc));
        let dst_bmp = CreateCompatibleBitmap(screen_dc, w, h);
        let src_dc = CreateCompatibleDC(Some(screen_dc));
        let _ = ReleaseDC(None, screen_dc);
        let ok = !dst_bmp.is_invalid() && {
            let old_dst = SelectObject(dst_dc, dst_bmp.into());
            let old_src = SelectObject(src_dc, snapshot.into());
            let _ = PatBlt(dst_dc, 0, 0, w, h, BLACKNESS);
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: DIM_ALPHA, AlphaFormat: 0 };
            let ok = AlphaBlend(dst_dc, 0, 0, w, h, src_dc, 0, 0, w, h, blend).as_bool();
            SelectObject(src_dc, old_src);
            SelectObject(dst_dc, old_dst);
            ok
        };
        let _ = DeleteDC(src_dc);
        let _ = DeleteDC(dst_dc);
        if !ok {
            let _ = DeleteObject(dst_bmp.into());
            return None;
        }
        Some(dst_bmp)
    }
}

/// 抠出来的一块: 自顶向下的 BGRA 像素
struct Region {
    pixels: Vec<u8>,
    w: i32,
    h: i32,
    /// 选区的左上角在这张图里的位置 (垫了白边就不是 0)
    offset: (i32, i32),
    /// 这张图 / 选区原来的大小 (缩小过就小于 1)
    scale: f64,
}

/// 从快照里抠出选区。for_ocr = 给引擎认的: 太大 (超过备用引擎的上限) 先等比缩小,
/// 太小 (OneOCR 要求每边至少 50) 垫白边; 否则原样抠
fn extract_region(st: &Capture, r: RECT, for_ocr: bool) -> Option<Region> {
    let (sel_w, sel_h) = (r.right - r.left, r.bottom - r.top);
    let scale = if for_ocr { 1.0_f64.min(winrt::MAX_IMAGE_DIMENSION as f64 / sel_w.max(sel_h) as f64) } else { 1.0 };
    let (cw, ch) = (((sel_w as f64 * scale) as i32).max(1), ((sel_h as f64 * scale) as i32).max(1));
    // 框一行小字时高度常常不到 50: 四周垫白, 字留在中间
    let (pw, ph) = if for_ocr { (cw.max(64), ch.max(64)) } else { (cw, ch) };
    let (ox, oy) = ((pw - cw) / 2, (ph - ch) / 2);
    unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return None;
        }
        let src_dc = CreateCompatibleDC(Some(screen_dc));
        let dst_dc = CreateCompatibleDC(Some(screen_dc));
        let dst_bmp = CreateCompatibleBitmap(screen_dc, pw, ph);
        let _ = ReleaseDC(None, screen_dc);
        if dst_bmp.is_invalid() {
            let _ = DeleteDC(src_dc);
            let _ = DeleteDC(dst_dc);
            return None;
        }
        let old_src = SelectObject(src_dc, st.snapshot.into());
        let old_dst = SelectObject(dst_dc, dst_bmp.into());
        let _ = PatBlt(dst_dc, 0, 0, pw, ph, WHITENESS);
        let ok = if scale < 1.0 {
            let _ = SetStretchBltMode(dst_dc, HALFTONE);
            let _ = SetBrushOrgEx(dst_dc, 0, 0, None);
            StretchBlt(dst_dc, ox, oy, cw, ch, Some(src_dc), r.left, r.top, sel_w, sel_h, SRCCOPY).as_bool()
        } else {
            BitBlt(dst_dc, ox, oy, cw, ch, Some(src_dc), r.left, r.top, SRCCOPY).is_ok()
        };
        SelectObject(src_dc, old_src);
        SelectObject(dst_dc, old_dst); // GetDIBits 之前位图不能选在 DC 里
        let _ = DeleteDC(src_dc);
        let mut buf = vec![0u8; (pw * ph * 4) as usize];
        let mut bmi = BITMAPINFO {
            // biHeight 取负 = 自顶向下
            bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: pw, biHeight: -ph, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() },
            ..Default::default()
        };
        let copied = if ok { GetDIBits(dst_dc, dst_bmp, 0, ph as u32, Some(buf.as_mut_ptr() as *mut _), &mut bmi, DIB_RGB_COLORS) } else { 0 };
        let _ = DeleteObject(dst_bmp.into());
        let _ = DeleteDC(dst_dc);
        if copied == 0 {
            return None;
        }
        // GetDIBits 出来的 A 是 0, 引擎会当成全透明: 置成不透明
        for px in buf.as_chunks_mut::<4>().0 {
            px[3] = 0xFF;
        }
        Some(Region { pixels: buf, w: pw, h: ph, offset: (ox, oy), scale })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::w;

    /// 白底黑字画一张图 (自顶向下 BGRA)
    fn render(lines: &[PCWSTR], w: i32, h: i32) -> Vec<u8> {
        unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            let bmp = CreateCompatibleBitmap(screen, w, h);
            let _ = ReleaseDC(None, screen);
            let old = SelectObject(dc, bmp.into());
            let _ = PatBlt(dc, 0, 0, w, h, WHITENESS);
            let font = CreateFontW(-36, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Microsoft YaHei UI"));
            let old_font = SelectObject(dc, font.into());
            for (i, line) in lines.iter().enumerate() {
                let _ = TextOutW(dc, 30, 20 + 60 * i as i32, line.as_wide());
            }
            SelectObject(dc, old_font);
            SelectObject(dc, old);
            let mut buf = vec![0u8; (w * h * 4) as usize];
            let mut bmi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
            GetDIBits(dc, bmp, 0, h as u32, Some(buf.as_mut_ptr() as *mut _), &mut bmi, DIB_RGB_COLORS);
            let _ = DeleteObject(font.into());
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(dc);
            buf.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 0xFF);
            buf
        }
    }

    /// 两个引擎都真的认一遍 (要 Win11 的截图工具 + 系统的中英文 OCR 语言包, 所以平时不跑):
    /// `cargo test -p obtrans engines -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn engines_read_mixed_text() {
        let px = render(&[w!("Translate this sentence, please."), w!("截图翻译：中英文 mixed 识别 2026")], 900, 160);
        let check = |name: &str, lines: Vec<OcrLine>| {
            println!("{name}: {lines:?}");
            let flat = lines.iter().map(|l| l.text.replace(' ', "")).collect::<String>();
            assert!(flat.contains("Translatethissentence") && flat.contains("截图翻译") && flat.contains("2026"), "{name}: {lines:?}");
            // 位置: 两行, 字是从 (30, 20) 和 (30, 80) 画起的 36 像素高的字
            assert_eq!(lines.len(), 2, "{name}");
            for (l, top) in lines.iter().zip([20.0, 80.0]) {
                assert!((l.x - 30.0).abs() < 12.0 && l.y > top - 6.0 && l.y + l.h < top + 60.0 && l.h > 20.0 && l.w > 300.0, "{name}: {l:?}");
            }
        };
        check("oneocr", oneocr::recognize_bgra(&px, 900, 160).expect("OneOCR 不可用 (没有 Win11 截图工具?)"));
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        check("winrt", winrt::recognize_bgra(&px, 900, 160).ok().expect("WinRT OCR 不可用 (没装语言包?)"));
        check("recognize", recognize(&px, 900, 160).unwrap());
    }
}
