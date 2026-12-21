//! 屏幕翻译: 框选的那一块上面钉一个置顶的小窗口, 先放原图, 一条光带上下扫着等结果;
//! 译好后光带再扫一趟, 扫过的地方换成中文译文 (盖住原文, 画在原来的位置)。不管原文是什么语言, 一律译成中文。
//!
//! 之后它就像一张钉在屏幕上的图 (手感照 hotkit 的贴图): 拖动 = 挪位置; 滚轮 = 缩放 (光标指着的那一点不动);
//! 双击 / Esc = 关掉; Ctrl+C = 复制译文; 右键 = 菜单 (复制译文、复制原文、放进翻译窗口、关闭)。一次只留一张。
//! 识别或翻译出错时不在这儿显示 (框可能小得放不下一句话): 关掉自己, 交给翻译窗口去说。

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use obtrans_core::{Block, Lang, OcrLine, blocks, detect, line_requests};
use obui::card::{popup_menu, rect};
use obui::win::{fill, luminance};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::{app, config};

const CLASS: PCWSTR = w!("ObTransInPlace");
/// 后台认完翻完了: wParam = 第几次, lParam = `Box<Result<Done, String>>`
const WM_RESULT: u32 = WM_APP + 1;
const TIMER_FRAME: usize = 1;
/// 「已复制」的提示该收了
const TIMER_COPIED: usize = 2;
const MIN_ZOOM: f32 = 0.2;
const MAX_ZOOM: f32 = 5.0;
/// 四周的边框 (强调色), 让人看得出这是盖在上面的一层
const BORDER: i32 = 2;
/// 等结果时光带从上扫到下一趟要多久
const SWEEP_MS: f32 = 2200.0;
/// 结果出来后揭开译文的那一趟
const REVEAL_MS: f32 = 900.0;

/// 第几次显示: 上一次的结果晚到了不能画到这一次的窗口上
static SEQ: AtomicUsize = AtomicUsize::new(0);

/// 一段原文和它的译文
struct Piece {
    block: Block,
    text: String,
}

struct Done {
    pieces: Vec<Piece>,
    source: String,
    translated: String,
}

#[derive(PartialEq)]
enum Phase {
    /// 等结果: 光带一趟趟地扫
    Scanning,
    /// 结果到了: 光带再扫一趟, 扫过的地方换成译文
    Revealing,
    Shown,
}

/// 32 位的位图, 像素能直接读写 (自顶向下 BGRA)
struct Dib {
    bmp: HBITMAP,
    bits: *mut u8,
    w: i32,
    h: i32,
}

impl Dib {
    fn new(w: i32, h: i32) -> Option<Dib> {
        let bmi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bmp = unsafe { CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) }.ok()?;
        (!bits.is_null()).then_some(Dib { bmp, bits: bits as *mut u8, w, h })
    }
    fn px(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.bits, (self.w * self.h * 4) as usize) }
    }
    fn px_mut(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h * 4) as usize) }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.bmp.into());
        }
    }
}

struct View {
    hwnd: HWND,
    seq: usize,
    /// 原图
    base: Dib,
    /// 画好译文的图 (结果到了才有)
    done: Option<Dib>,
    /// 重画用的后备位图 (原图大小; 缩放过就拉伸着贴到窗口上)
    buf: Dib,
    zoom: f32,
    /// 刚复制过: 中间亮一下「已复制」
    copied: bool,
    /// 光带: 1 像素宽, 带透明度, 画的时候横向拉满
    band: Dib,
    phase: Phase,
    /// 这一阶段是什么时候开始的
    since: Instant,
    source: String,
    translated: String,
}

thread_local! {
    static STATE: RefCell<Option<View>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut View) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

/// 在屏幕上 at 这个位置盖一个窗口, 先放原图 (pixels: 自顶向下 BGRA, w×h), 后台调 recognize 认字、翻译, 好了换成译文
pub fn show(at: POINT, pixels: Vec<u8>, w: i32, h: i32, recognize: impl FnOnce() -> Result<Vec<OcrLine>, String> + Send + 'static) {
    close();
    let seq = SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    let band_h = (h / 3).clamp(24, 120);
    let (Some(mut base), Some(buf), Some(mut band)) = (Dib::new(w, h), Dib::new(w, h), Dib::new(1, band_h)) else {
        return app::ocr_failed("截图翻译失败: 内存不够".to_string());
    };
    base.px_mut().copy_from_slice(&pixels);
    paint_band(&mut band);
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        // 已经注册过就是失败, 不用管
        RegisterClassW(&WNDCLASSW { style: CS_DROPSHADOW, lpfnWndProc: Some(proc), hInstance: hinst, hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), lpszClassName: CLASS, ..Default::default() });
        let Ok(hwnd) = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW, CLASS, w!("ObTrans"), WS_POPUP, at.x - BORDER, at.y - BORDER, w + BORDER * 2, h + BORDER * 2, None, None, Some(hinst), None) else {
            return app::ocr_failed("截图翻译失败: 窗口没建出来".to_string());
        };
        // 不要淡入: 要像屏幕上那一块原地变了
        let off: i32 = 1;
        let _ = windows::Win32::Graphics::Dwm::DwmSetWindowAttribute(hwnd, windows::Win32::Graphics::Dwm::DWMWA_TRANSITIONS_FORCEDISABLED, &off as *const i32 as *const c_void, 4);
        STATE.with(|s| *s.borrow_mut() = Some(View { hwnd, seq, base, done: None, buf, band, zoom: 1.0, copied: false, phase: Phase::Scanning, since: Instant::now(), source: String::new(), translated: String::new() }));
        let _ = ShowWindow(hwnd, SW_SHOW);
        app::force_foreground(hwnd);
        let _ = SetFocus(Some(hwnd));
        log::info!("inplace: #{seq} shown, {w}x{h} at ({}, {}), foreground: {}", at.x, at.y, GetForegroundWindow() == hwnd);
        SetTimer(Some(hwnd), TIMER_FRAME, 16, None);

        let target = hwnd.0 as isize;
        std::thread::spawn(move || {
            let started = Instant::now();
            let result = recognize().and_then(translate);
            log::info!("inplace: #{seq} {} in {:?}", if result.is_ok() { "done" } else { "failed" }, started.elapsed());
            let ptr = Box::into_raw(Box::new(result));
            // 窗口已经关了: 自己收回来
            if PostMessageW(Some(HWND(target as *mut _)), WM_RESULT, WPARAM(seq), LPARAM(ptr as isize)).is_err() {
                drop(Box::from_raw(ptr));
            }
        });
    }
}

/// 关掉屏幕上的译文。返回原来是不是开着 (开着的话调用方要等它从屏幕上消失再截屏)
pub fn close() -> bool {
    // 先把句柄拿出来再关: DestroyWindow 会同步回到 proc 里动 STATE
    match with(|v| v.hwnd) {
        Some(hwnd) => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            true
        }
        None => false,
    }
}

/// 认出的各行 → 按位置分段 → 一次翻成中文 → 译文按行对回各段 (在后台线程)
fn translate(lines: Vec<OcrLine>) -> Result<Done, String> {
    let all = blocks(&lines);
    let source = all.iter().map(|b| b.text.as_str()).collect::<Vec<_>>().join("\n");
    // 已经是中文的段不翻也不动
    let todo: Vec<usize> = (0..all.len()).filter(|&i| !is_chinese(&all[i].text)).collect();
    if todo.is_empty() {
        return Err("框到的文字已经是中文了。屏幕翻译只译成中文，要译成英文请用截图翻译".to_string());
    }
    let cfg = config::get();
    let engine = cfg.engine_of(&cfg.engine);
    let text = todo.iter().map(|&i| all[i].text.as_str()).collect::<Vec<_>>().join("\n");
    let translated = app::send_all(engine.kind, line_requests(&engine, &text))?.text;
    let out: Vec<&str> = translated.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    log::info!("inplace: {} lines, {} blocks, {} to translate, {} translated", lines.len(), all.len(), todo.len(), out.len());
    if out.len() == todo.len() {
        // 「复制译文」给的是整块的: 没翻的段 (本来就是中文的) 原样留在原来的位置上
        let mut whole: Vec<&str> = all.iter().map(|b| b.text.as_str()).collect();
        for (&i, t) in todo.iter().zip(&out) {
            whole[i] = t;
        }
        let translated = whole.join("\n");
        let pieces = todo.iter().zip(&out).map(|(&i, t)| Piece { block: all[i].clone(), text: t.to_string() }).collect();
        return Ok(Done { pieces, source, translated });
    }
    // 行数对不上 (AI 把几行并成了一行之类): 没法按段摆, 整块当一段
    let of = |f: fn(&Block) -> f32, pick: fn(f32, f32) -> f32, from: f32| todo.iter().map(|&i| f(&all[i])).fold(from, pick);
    let (x, y) = (of(|b| b.x, f32::min, f32::MAX), of(|b| b.y, f32::min, f32::MAX));
    let (r, b) = (of(|b| b.x + b.w, f32::max, 0.0), of(|b| b.y + b.h, f32::max, 0.0));
    let line_h = of(|b| b.line_h, |a, b| a + b, 0.0) / todo.len() as f32;
    let translated = out.join("\n");
    Ok(Done { pieces: vec![Piece { block: Block { text, x, y, w: r - x, h: b - y, line_h, lines: 2 }, text: translated.clone() }], source, translated })
}

/// 这一段是不是已经是中文 (有汉字、汉字不比英文单词少, 而且没有假名和谚文: 日文里也全是汉字)
fn is_chinese(text: &str) -> bool {
    detect(text) == Lang::Zh && !text.chars().any(|c| matches!(c, '\u{3040}'..='\u{30FF}' | '\u{AC00}'..='\u{D7AF}'))
}

// ───────────── 把译文画到原文的位置 ─────────────

/// 一段译文怎么摆
struct Layout {
    text: Vec<u16>,
    /// 用底色盖掉的那一块 (原文 + 译文占的地方)
    cover: RECT,
    /// 译文画在哪
    at: RECT,
    /// 字号 (像素)
    px: i32,
    bg: COLORREF,
    fg: COLORREF,
}

fn text_font(px: i32) -> HFONT {
    unsafe { CreateFontW(-px, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Microsoft YaHei UI")) }
}

/// 原图上把每段原文盖掉、画上译文, 得到一张新图
fn compose(base: &Dib, pieces: &[Piece]) -> Option<Dib> {
    let mut out = Dib::new(base.w, base.h)?;
    out.px_mut().copy_from_slice(base.px());
    unsafe {
        let dc = CreateCompatibleDC(None);
        let old = SelectObject(dc, out.bmp.into());
        SetBkMode(dc, TRANSPARENT);
        // 译文和原文一样的段不动 (数字、代码、本来就是目标语言的)
        let layouts: Vec<Layout> = (0..pieces.len()).filter(|&i| pieces[i].text.trim() != pieces[i].block.text.trim()).map(|i| layout(dc, base, &pieces[i])).collect();
        // 先全盖完再写字: 挨得近的两段, 后一段的底色不会盖掉前一段的字
        for l in &layouts {
            fill(dc, &l.cover, l.bg);
        }
        for l in &layouts {
            let font = text_font(l.px);
            let old_font = SelectObject(dc, font.into());
            SetTextColor(dc, l.fg);
            let (mut text, mut at) = (l.text.clone(), l.at);
            DrawTextW(dc, &mut text, &mut at, DT_WORDBREAK | DT_NOPREFIX);
            SelectObject(dc, old_font);
            let _ = DeleteObject(font.into());
        }
        SelectObject(dc, old);
        let _ = DeleteDC(dc);
    }
    Some(out)
}

/// 一段译文摆在哪、多大的字、什么颜色。
///
/// 字号从原文的行高起。译文比原文长、放不下时, 先看旁边有没有空地: 单行的 (按钮、标题) 往右占, 都可以往下占,
/// 占到碰见别的东西为止 (看像素: 和底色不一样的就是别的字、图标、边框); 没有空地才一号一号缩字, 最小缩到六成
fn layout(dc: HDC, base: &Dib, piece: &Piece) -> Layout {
    let b = &piece.block;
    let (iw, ih) = (base.w, base.h);
    let (bx, by) = ((b.x as i32).clamp(0, iw - 1), (b.y as i32).clamp(0, ih - 1));
    let (br, bb) = (((b.x + b.w).ceil() as i32).clamp(bx + 1, iw), ((b.y + b.h).ceil() as i32).clamp(by + 1, ih));
    let lh = b.line_h.max(6.0);
    let pad = ((lh * 0.2) as i32).max(2);
    // 盖原文时往行框外多盖的一丁点 (g、y 的尾巴有时伸出框一两个像素); 不能多: 扩出去会盖到这块底色外面的东西
    let m = ((lh * 0.08).round() as i32).max(1);
    let all = base.px();
    let bg = background(all, iw, rect(bx, by, br, bb));
    let fg = foreground(all, iw, rect(bx, by, br, bb), bg);

    let right = clear_to(all, iw, ih, bg, rect(bx, by, (br + m).min(iw), bb), false) - pad;
    let max_w = if b.lines == 1 { (right - bx).max(br - bx) } else { br - bx };
    let bottom = clear_to(all, iw, ih, bg, rect(bx, by, (bx + max_w).min(iw), (bb + m).min(ih)), true) - m;

    let text: Vec<u16> = piece.text.encode_utf16().collect();
    let measure = |px: i32| unsafe {
        let font = text_font(px);
        let old = SelectObject(dc, font.into());
        let mut rc = rect(0, 0, max_w, 0);
        let h = DrawTextW(dc, &mut text.clone(), &mut rc, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
        let mut tm = TEXTMETRICW::default();
        let _ = GetTextMetricsW(dc, &mut tm);
        SelectObject(dc, old);
        let _ = DeleteObject(font.into());
        (rc.right, h, tm.tmHeight)
    };
    let start = ((lh / box_per_em(&b.text)).round() as i32).max(8);
    let min = (start * 6 / 10).max(9).min(start);
    let mut px = start;
    // (宽, 高, 一行的高, 是不是原文的框里就放得下)
    let (tw, th, line, inside) = loop {
        let (tw, th, line) = measure(px);
        // 字体自带的行间空白 (行高比字号多出来的那截) 不算超
        let inside = th <= (bb - by) + (line - px).max(0) + pad;
        if inside || th <= bottom - by || px <= min {
            break (tw, th, line, inside);
        }
        px -= 1;
    };
    // 框里放得下: 对着原文的中线摆。放不下: 从原文的顶上起往下排, 最多排到下面那个东西跟前
    let top = if inside { ((by + bb - th) / 2).max(0) } else { (by - (line - px) / 2).max(0) };
    let at = rect(bx, top, bx + tw.clamp(1, max_w.max(1)), (top + th).min(bottom.max(bb)));
    // 盖掉原文的行框; 译文真的比它宽 / 多出了行才跟着往右、往下加 (译文那一块最下面是字体自带的行间空白, 没有笔画, 不算)。
    let (cr, cb) = (br.max(at.right), bb.max(at.bottom - (line - px).max(0)));
    // 一条线上是不是大半都不是底色 (那就是到了这块底色的边, 不是零星的笔画)
    let foreign = |r: RECT| {
        let (xs, ys) = (r.left.max(0)..r.right.min(iw), r.top.max(0)..r.bottom.min(ih));
        let n = xs.len() * ys.len();
        n > 0 && ys.map(|y| xs.clone().filter(|&x| differs(all, iw, bg, x, y)).count()).sum::<usize>() * 2 > n
    };
    // 每一边往外挪多少。at(k) = 这一边往里数第 k 条线 (-1 = 紧挨着的外面那条)。字贴着色块的边时行框会伸出去一点:
    // 伸出去了就往里收 (最多收三成行高); 外面紧挨着别的颜色就不动; 都不是才往外多盖 m (盖住伸出框的笔画尾巴)
    let settle = |at: &dyn Fn(i32) -> RECT| match (0..(lh * 0.3) as i32).take_while(|&k| foreign(at(k))).count() as i32 {
        0 if foreign(at(-1)) => 0,
        0 => m,
        inset => -inset,
    };
    let cover = rect(
        (bx - settle(&|k| rect(bx + k, by, bx + k + 1, bb))).max(0),
        (by - settle(&|k| rect(bx, by + k, br, by + k + 1))).max(0),
        (cr + settle(&|k| rect(cr - 1 - k, by, cr - k, bb))).min(iw),
        (cb + settle(&|k| rect(bx, cb - 1 - k, br, cb - k))).min(ih),
    );
    Layout { text, cover, at, px, bg: COLORREF(bg[0] as u32 | (bg[1] as u32) << 8 | (bg[2] as u32) << 16), fg }
}

/// 图里 (x, y) 这个像素是不是明显不是底色 (别的字、图标、边框、另一块底色)
fn differs(px: &[u8], iw: i32, bg: [u8; 3], x: i32, y: i32) -> bool {
    let i = ((y * iw + x) * 4) as usize;
    (0..3).map(|k| (px[i + 2 - k] as i32 - bg[k] as i32).abs()).sum::<i32>() > 60
}

/// 从 r 的右边 (down = 下边) 往外找, 第一条上面有别的东西的列 / 行在哪; 一路干净就是图的边
fn clear_to(px: &[u8], iw: i32, ih: i32, bg: [u8; 3], r: RECT, down: bool) -> i32 {
    let dirty = |x: i32, y: i32| differs(px, iw, bg, x, y);
    if down { (r.bottom..ih).find(|&y| (r.left..r.right).any(|x| dirty(x, y))).unwrap_or(ih) } else { (r.right..iw).find(|&x| (r.top..r.bottom).any(|y| dirty(x, y))).unwrap_or(iw) }
}

/// OCR 给的行框高度是字号 (em) 的多少倍, 用来从行高倒推原文的字号。
///
/// 实测 (OneOCR, 14 ~ 36 像素的字): 一般的行是 1.15 ~ 1.25 倍; 只有没有往下出头的字母 (g j p q y…) 的英文短词矮一截,
/// 0.9 ~ 1.0 倍 —— "Save" 的框就比旁边 "Open settings" 的矮, 不分开算两个按钮的译文会一大一小。
/// 引擎给的框本身有一两个像素的出入, 所以译文的字号和原文差一号是常事
fn box_per_em(source: &str) -> f32 {
    let deep = source.chars().any(|c| "gjpqy,;()[]{}|_".contains(c));
    if source.is_ascii() && source.len() < 12 && !deep { 0.95 } else { 1.18 }
}

/// 一段的底色 [R, G, B]: 它外框那一圈上最多的颜色 (字在框里面, 圈上基本都是背景)
fn background(px: &[u8], iw: i32, r: RECT) -> [u8; 3] {
    // 颜色粗分成 32 级再数, 抗锯齿和轻微的渐变算同一种; 值 = (个数, 各通道的和)
    let mut seen: HashMap<u16, (u32, [u32; 3])> = HashMap::new();
    let mut add = |x: i32, y: i32| {
        let p = &px[((y * iw + x) * 4) as usize..];
        let e = seen.entry((p[2] as u16 >> 3) << 10 | (p[1] as u16 >> 3) << 5 | p[0] as u16 >> 3).or_default();
        e.0 += 1;
        for k in 0..3 {
            e.1[k] += p[2 - k] as u32;
        }
    };
    for x in r.left..r.right {
        add(x, r.top);
        add(x, r.bottom - 1);
    }
    for y in r.top..r.bottom {
        add(r.left, y);
        add(r.right - 1, y);
    }
    let (n, sum) = seen.values().max_by_key(|v| v.0).copied().unwrap_or((1, [255; 3]));
    sum.map(|s| (s / n) as u8)
}

/// 一段的字色: 框里和底色差得最远的那批像素 (笔画的芯) 的平均色; 没什么反差 (认错了 / 字很淡) 就用黑或白
fn foreground(px: &[u8], iw: i32, r: RECT, bg: [u8; 3]) -> COLORREF {
    // 大段文字不用每个像素都看: 抽着看, 最多两万个左右
    let step = ((((r.right - r.left) * (r.bottom - r.top)) as f32 / 20000.0).sqrt().ceil() as usize).max(1);
    let samples = || (r.top..r.bottom).step_by(step).flat_map(move |y| (r.left..r.right).step_by(step).map(move |x| ((y * iw + x) * 4) as usize));
    let dist = |i: usize| (0..3).map(|k| (px[i + 2 - k] as i32 - bg[k] as i32).abs()).sum::<i32>();
    let far = samples().map(dist).max().unwrap_or(0);
    if far < 90 {
        let bg = COLORREF(bg[0] as u32 | (bg[1] as u32) << 8 | (bg[2] as u32) << 16);
        return if luminance(bg) > 0.5 { COLORREF(0x00202020) } else { COLORREF(0x00F0F0F0) };
    }
    let (mut n, mut sum) = (0u32, [0u32; 3]);
    for i in samples().filter(|&i| dist(i) * 5 >= far * 4) {
        n += 1;
        for k in 0..3 {
            sum[k] += px[i + 2 - k] as u32;
        }
    }
    let c = sum.map(|s| s / n.max(1));
    COLORREF(c[0] | c[1] << 8 | c[2] << 16)
}

// ───────────── 光带和重画 ─────────────

/// 光带: 上面透明, 越往下越亮, 最底下一条实线 (往下扫时像拖着一截尾巴)。颜色要预乘透明度
fn paint_band(band: &mut Dib) {
    let c = app::ACCENT.0;
    let (r, g, b) = ((c & 0xFF) as f32, (c >> 8 & 0xFF) as f32, (c >> 16 & 0xFF) as f32);
    let n = band.h as usize;
    for (i, p) in band.px_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let t = (i + 1) as f32 / n as f32;
        let a = if i + 2 >= n { 0.95 } else { t * t * 0.4 };
        *p = [(b * a) as u8, (g * a) as u8, (r * a) as u8, (a * 255.0) as u8];
    }
}

/// 0..1 → 0..1, 两头慢中间快
fn ease(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

unsafe fn paint(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
    with(|v| unsafe {
        let (w, h) = (v.base.w, v.base.h);
        let ms = v.since.elapsed().as_secs_f32() * 1000.0;
        // 光带的底边扫到了哪 (图里的 y); None = 不画光带
        let travel = (h + v.band.h) as f32;
        let line = match v.phase {
            Phase::Scanning => Some((ease(ms % SWEEP_MS / SWEEP_MS) * travel) as i32),
            Phase::Revealing if ms < REVEAL_MS => Some((ease(ms / REVEAL_MS) * travel) as i32),
            Phase::Revealing => {
                v.phase = Phase::Shown;
                let _ = KillTimer(Some(hwnd), TIMER_FRAME);
                None
            }
            Phase::Shown => None,
        };
        // 先在后备位图上按原图大小拼好: 原图 → 译文 (光带扫过的那一截, 扫完了就是全部) → 光带
        let buf_dc = CreateCompatibleDC(Some(hdc));
        let old_buf = SelectObject(buf_dc, v.buf.bmp.into());
        let src_dc = CreateCompatibleDC(Some(hdc));
        let old_src = SelectObject(src_dc, v.base.bmp.into());
        let _ = BitBlt(buf_dc, 0, 0, w, h, Some(src_dc), 0, 0, SRCCOPY);
        if let Some(done) = v.done.as_ref().filter(|_| v.phase != Phase::Scanning) {
            SelectObject(src_dc, done.bmp.into());
            let _ = BitBlt(buf_dc, 0, 0, w, line.map_or(h, |y| y.min(h)), Some(src_dc), 0, 0, SRCCOPY);
        }
        if let Some(y) = line {
            SelectObject(src_dc, v.band.bmp.into());
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            let _ = AlphaBlend(buf_dc, 0, y - v.band.h, w, v.band.h, src_dc, 0, 0, 1, v.band.h, blend);
        }
        // 贴到窗口上: 边框里面那一块, 缩放过就拉伸
        let rc = obui::win::client_rect(hwnd);
        let (dw, dh) = (rc.right - BORDER * 2, rc.bottom - BORDER * 2);
        if (dw, dh) == (w, h) {
            let _ = BitBlt(hdc, BORDER, BORDER, w, h, Some(buf_dc), 0, 0, SRCCOPY);
        } else {
            SetStretchBltMode(hdc, HALFTONE);
            let _ = SetBrushOrgEx(hdc, 0, 0, None);
            let _ = StretchBlt(hdc, BORDER, BORDER, dw, dh, Some(buf_dc), 0, 0, w, h, SRCCOPY);
        }
        for edge in [rect(0, 0, rc.right, BORDER), rect(0, rc.bottom - BORDER, rc.right, rc.bottom), rect(0, 0, BORDER, rc.bottom), rect(rc.right - BORDER, 0, rc.right, rc.bottom)] {
            fill(hdc, &edge, app::ACCENT);
        }
        if v.copied {
            toast(hwnd, hdc, rc, "已复制译文");
        }
        SelectObject(src_dc, old_src);
        let _ = DeleteDC(src_dc);
        SelectObject(buf_dc, old_buf);
        let _ = DeleteDC(buf_dc);
    });
    unsafe {
        let _ = EndPaint(hwnd, &ps);
    }
}

/// 窗口正中一个深色的小条, 上面一句白字
unsafe fn toast(hwnd: HWND, hdc: HDC, rc: RECT, text: &str) {
    unsafe {
        let px = 15 * windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd) as i32 / 96;
        let font = text_font(px);
        let old = SelectObject(hdc, font.into());
        let mut text: Vec<u16> = text.encode_utf16().collect();
        let mut size = SIZE::default();
        let _ = GetTextExtentPoint32W(hdc, &text, &mut size);
        let (cx, cy) = (rc.right / 2, rc.bottom / 2);
        let mut pill = rect(cx - size.cx / 2 - px, cy - size.cy / 2 - px / 2, cx + size.cx / 2 + px, cy + size.cy / 2 + px / 2);
        fill(hdc, &pill, COLORREF(0x00303030));
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, COLORREF(0x00FFFFFF));
        DrawTextW(hdc, &mut text, &mut pill, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
        SelectObject(hdc, old);
        let _ = DeleteObject(font.into());
    }
}

/// 滚轮一格缩放 10%, 光标指着的那一点不动 (同 hotkit 的贴图)
fn zoom(hwnd: HWND, notches: f32, cursor: POINT) {
    let Some((old, w, h)) = with(|v| (v.zoom, v.base.w, v.base.h)) else { return };
    let new = (old * 1.1f32.powf(notches)).clamp(MIN_ZOOM, MAX_ZOOM);
    if (new - old).abs() < 1e-4 {
        return;
    }
    let mut rc = RECT::default();
    unsafe {
        let _ = GetWindowRect(hwnd, &mut rc);
    }
    let (ow, oh) = ((rc.right - rc.left).max(1) as f32, (rc.bottom - rc.top).max(1) as f32);
    let (nw, nh) = ((w as f32 * new).round() as i32 + BORDER * 2, (h as f32 * new).round() as i32 + BORDER * 2);
    let (fx, fy) = (((cursor.x - rc.left) as f32 / ow).clamp(0.0, 1.0), ((cursor.y - rc.top) as f32 / oh).clamp(0.0, 1.0));
    with(|v| v.zoom = new);
    unsafe {
        let _ = SetWindowPos(hwnd, None, cursor.x - (fx * nw as f32).round() as i32, cursor.y - (fy * nh as f32).round() as i32, nw, nh, SWP_NOZORDER | SWP_NOACTIVATE);
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

/// 把译文放进剪贴板, 窗口中间亮一秒「已复制」
fn copy_translation(hwnd: HWND) {
    let Some(t) = with(|v| v.translated.clone()).filter(|t| !t.is_empty()) else { return };
    crate::selection::copy_text(&t);
    with(|v| v.copied = true);
    unsafe {
        SetTimer(Some(hwnd), TIMER_COPIED, crate::COPIED_MS, None);
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

fn menu(hwnd: HWND) {
    let Some((ready, source)) = with(|v| (v.done.is_some(), v.source.clone())) else { return };
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
        // 菜单要有前台窗口才会在点别处时自己收起
        let _ = SetForegroundWindow(hwnd);
    }
    let items = [(1, "复制译文", ready), (2, "复制原文", ready), (3, "放进翻译窗口", ready), (0, "", true), (4, "关闭", true)];
    // 菜单开着的时候窗口照常收消息 (光带接着扫), 所以上面先把要用的拷出来, 不占着 STATE
    match popup_menu(hwnd, rect(pt.x, pt.y, pt.x, pt.y), false, &items, 0) {
        1 => copy_translation(hwnd),
        2 => crate::selection::copy_text(&source),
        3 => {
            close();
            app::open_text(&source);
        }
        4 => {
            close();
        }
        _ => {}
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        // 整个窗口都当标题栏: 拖动交给系统
        WM_NCHITTEST => LRESULT(HTCAPTION as isize),
        WM_NCLBUTTONDBLCLK => {
            close();
            LRESULT(0)
        }
        WM_NCRBUTTONUP => {
            menu(hwnd);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let notches = ((wp.0 >> 16) & 0xFFFF) as i16 as f32 / 120.0;
            zoom(hwnd, notches, POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32 });
            LRESULT(0)
        }
        WM_TIMER => {
            if wp.0 == TIMER_COPIED {
                with(|v| v.copied = false);
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_COPIED);
                }
            }
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_PAINT => {
            unsafe { paint(hwnd) };
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_RESULT => {
            let result = *unsafe { Box::from_raw(lp.0 as *mut Result<Done, String>) };
            if with(|v| v.seq) != Some(wp.0) {
                return LRESULT(0); // 上一次的结果晚到了
            }
            match result {
                Ok(done) => {
                    with(|v| {
                        v.done = compose(&v.base, &done.pieces);
                        (v.source, v.translated) = (done.source, done.translated);
                        (v.phase, v.since) = (Phase::Revealing, Instant::now());
                    });
                }
                Err(e) => {
                    close();
                    app::ocr_failed(e);
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 => {
            close();
            LRESULT(0)
        }
        WM_KEYDOWN if wp.0 == 'C' as usize && unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0 => {
            copy_translation(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_FRAME);
            }
            // 拿出来再放掉: 不在借着 STATE 的时候释放位图
            let view = STATE.with(|s| s.try_borrow_mut().ok().and_then(|mut s| s.take()));
            drop(view);
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}
