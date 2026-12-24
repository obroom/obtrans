//! 设置窗口: obui 的卡片界面 (左边导航, 右边一张张卡片), 改了马上生效并存盘。
//!
//! 左边三页: 常规 (快捷键、开机启动) / 翻译引擎 / 关于 (版本、更新、效率搭档)。
//! 翻译引擎页是一个列表: Google 内置, 下面是用户加的 AI 服务, 点一个进去编辑 (名称 / 接口格式 / 地址 / Key / 模型)。
//! 卡片是自己画的; 输入框是四个真的 EDIT 子窗口, 摆在画出来的框里 (输入法、选中、粘贴都是系统的)。

use std::cell::RefCell;

use obtrans_core::{Engine, Kind, Translation};
use obui::card::{self, Fonts, Frame, Pal, rect};
use obui::win::{blend, client_rect, ctl_brush, dress, invalidate, move_window, send, show};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::ID2D1DCRenderTarget;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{EM_SETPASSWORDCHAR, WM_MOUSELEAVE};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

use crate::app::{self, get_text, set_text};
use crate::config::{self, PRESETS};

const CLS: PCWSTR = w!("ObTransSettings");
/// 「测试」跑完了: lParam = `Box<(服务 id, Result<Translation, String>)>`
const WM_APP_TEST: u32 = WM_APP + 20;
/// 检查更新跑完了: lParam = `Box<(给用户看的结果, 有没有新版本)>`
const WM_APP_UPDATE: u32 = WM_APP + 21;

const REPO_URL: &str = "https://github.com/obroom/obtrans";
/// 检查更新用 GitHub 的「最新发布」接口, 不用自己的网站
const RELEASES_API: &str = "https://api.github.com/repos/obroom/obtrans/releases/latest";
const RELEASES_URL: &str = "https://github.com/obroom/obtrans/releases/latest";
/// 我们的其他程序 (关于页的「效率搭档」): (名字, 网址, 一句话介绍)。照 ObCleaner 的。
/// 图标在 assets/siblings, build.rs 按这个顺序编进去
const SIBLINGS: [(&str, &str, &str); 4] = [
    ("HotKit", "https://hotkit.app", "心流工具箱：轻巧、顺手、随心。"),
    ("ObCommander", "https://obcommander.com", "双栏文件管理器：高效、通达、专注。"),
    ("ObEdit", "https://obedit.obroom.com", "更好用的编辑器：轻巧、秒开、流畅。"),
    ("ObCleaner", "https://github.com/obroom/obcleaner", "系统清理工具：干净、彻底、安全。"),
];

/// 输入框: 名称 / 接口地址 / Key / 模型 (下标同 State::edits)
const E_NAME: usize = 0;
const E_URL: usize = 1;
const E_KEY: usize = 2;
const E_MODEL: usize = 3;

#[derive(Clone, PartialEq)]
enum Page {
    General,
    Engines,
    /// 编辑某个服务 (它的 id)
    Service(String),
    About,
}

/// 点了做什么
#[derive(Clone, Copy, PartialEq)]
enum Act {
    Nav(usize),
    Hotkey(usize),
    /// 快捷键框右端的 ✕
    ClearHotkey(usize),
    Autostart,
    /// 翻译窗口的字号 (弹菜单)
    FontSize,
    /// 添加服务 (弹预设菜单)
    Add,
    /// 打开第 i 个服务
    Open(usize),
    Back,
    /// 换接口格式 (弹菜单)
    Kind,
    /// API Key 框右端的眼睛: 显示 / 藏起来
    ShowKey,
    Test,
    Delete,
    Repo,
    Update,
    Download,
    Site(usize),
}

/// 左边导航: (图标, 名字)。Segoe Fluent Icons: E713 齿轮, E8C1 文字, E946 信息
const NAV: [(u16, &str); 3] = [(0xE713, "常规"), (0xE8C1, "翻译引擎"), (0xE946, "关于")];

struct State {
    hwnd: HWND,
    edits: [HWND; 4],
    fonts: Fonts,
    pal: Pal,
    page: Page,
    hits: Vec<(RECT, Act)>,
    hot: Option<Act>,
    down: Option<Act>,
    /// 正在录第几个快捷键
    recording: Option<usize>,
    rt: Option<ID2D1DCRenderTarget>,
    autostart: bool,
    /// API Key 正显示着原文 (换页就藏回去)
    key_shown: bool,
    testing: bool,
    /// 上次测试的结果 (成功时显示在按钮旁边)
    test: String,
    checking: bool,
    /// 上次检查更新的结果
    update: Option<String>,
    /// 上次检查发现了新版本: 按钮变成「下载」
    newer: bool,
    /// 右边内容往上滚了多少 (像素), 和上次排版时内容的总高 / 滚动条滑块的位置
    scroll: i32,
    content_h: i32,
    thumb: Option<RECT>,
    /// 鼠标在滑块上 (滑块加粗)
    thumb_hot: bool,
    /// 正在拖滑块: (按下时的 y, 按下时的 scroll)
    thumb_drag: Option<(i32, i32)>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// 借一下状态; 里面不要给窗口发消息 (会同步回调进来, 再借借不到)
fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

/// 消息循环里先问一声: 设置窗口开着时 Tab 在输入框之间走、Esc 关窗
pub fn is_dialog_message(msg: &MSG) -> bool {
    with(|s| s.hwnd).is_some_and(|h| unsafe { IsDialogMessageW(h, msg) }.as_bool())
}

pub fn open() {
    if let Some(h) = with(|s| s.hwnd) {
        unsafe {
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
        }
        app::force_foreground(h);
        return;
    }
    let (pal, dark) = app::theme();
    let fonts = Fonts::new();
    let th = fonts.th;
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        // 再次打开时类已经注册过, 这次会失败, 不碍事
        // CS_HREDRAW | CS_VREDRAW: 卡片宽度跟着窗口走, 改大小时要整个重画 (不然旧画面留在原处, 拉宽后一截截错位)
        RegisterClassW(&WNDCLASSW { style: CS_HREDRAW | CS_VREDRAW, lpfnWndProc: Some(proc), hInstance: hinst, hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), lpszClassName: CLS, ..Default::default() });
        let style = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN;
        let mut rc = rect(0, 0, th * 44, th * 25);
        let _ = AdjustWindowRectEx(&mut rc, style, false, WINDOW_EX_STYLE(0));
        let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
        let mut work = RECT::default();
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut work as *mut RECT as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
        let Ok(hwnd) = CreateWindowExW(WINDOW_EX_STYLE(0), CLS, w!("ObTrans 设置"), style, (work.left + work.right - w) / 2, (work.top + work.bottom - h) / 2, w, h, None, None, Some(hinst), None) else { return };
        let edit = |i: usize, extra: i32, hint: &str| {
            let e = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), None, WINDOW_STYLE(WS_CHILD.0 | WS_TABSTOP.0 | (ES_AUTOHSCROLL | extra) as u32), 0, 0, 0, 0, Some(hwnd), Some(HMENU((200 + i) as *mut _)), Some(hinst), None).unwrap_or_default();
            send(e, WM_SETFONT, fonts.body.0 as usize, 1);
            obui::cue::set(e, hint);
            obui::search_edit::attach(e); // 框里右边的 ✕ (ob 系列的输入框都有)
            e
        };
        let edits = [edit(E_NAME, 0, "显示在引擎下拉里的名字"), edit(E_URL, 0, "https://…"), edit(E_KEY, ES_PASSWORD, "加密后保存在这台电脑上"), edit(E_MODEL, 0, "以服务商文档里的名字为准")];
        STATE.with(|s| {
            *s.borrow_mut() = Some(State {
                hwnd,
                edits,
                fonts,
                pal,
                page: Page::General,
                hits: Vec::new(),
                hot: None,
                down: None,
                recording: None,
                rt: None,
                autostart: config::autostart(),
                key_shown: false,
                testing: false,
                test: String::new(),
                checking: false,
                update: None,
                newer: false,
                scroll: 0,
                content_h: 0,
                thumb: None,
                thumb_hot: false,
                thumb_drag: None,
            })
        });
        dress(hwnd, dark, pal.card, pal.fg);
        show_page(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOW);
        app::force_foreground(hwnd);
    }
}

// ───────────── 排版 ─────────────

fn group(pal: &Pal, fonts: &Fonts, f: &mut Frame<Act>, x0: i32, x1: i32, y: i32, title: &str) -> i32 {
    let th = fonts.th;
    f.text(rect(x0 + 2, y, x1, y + th * 3 / 2), title, fonts.strong, pal.fg, card::LEFT_MID);
    y + th * 3 / 2 + th / 4
}

/// 一张卡片 `[标签 + 灰字说明 | 控件]`; 控件由 ctl 画 (给它右边缘和竖直中线), 返回控件的左边缘。
/// click = 整张卡片都能点 (悬停变色), 比如服务列表里的一项
#[allow(clippy::too_many_arguments)]
fn row(pal: &Pal, fonts: &Fonts, f: &mut Frame<Act>, x0: i32, x1: i32, y: i32, label: &str, desc: &str, click: Option<Act>, ctl: impl FnOnce(&mut Frame<Act>, i32, i32) -> i32) -> i32 {
    row_indent(pal, fonts, f, x0, x1, y, 0, label, desc, click, ctl)
}

/// 同 [`row`], 文字往右让出 indent (左边放图标)
#[allow(clippy::too_many_arguments)]
fn row_indent(pal: &Pal, fonts: &Fonts, f: &mut Frame<Act>, x0: i32, x1: i32, y: i32, indent: i32, label: &str, desc: &str, click: Option<Act>, ctl: impl FnOnce(&mut Frame<Act>, i32, i32) -> i32) -> i32 {
    let (th, sth) = (fonts.th, fonts.sth);
    let h = if desc.is_empty() { th * 5 / 2 } else { th * 3 / 2 + th + sth };
    let rc = rect(x0, y, x1, y + h);
    let fill = match click {
        Some(a) => f.state_fill(a, Some(pal.card), blend(pal.fg, pal.card, 0.96), blend(pal.fg, pal.card, 0.92)),
        None => Some(pal.card),
    };
    f.rbox(rc, th as f32 * 0.35, fill, Some(pal.line));
    // 整张卡片的可点区域先进表: 卡片上的控件后进, 点控件时控件优先 (hit_at 倒着找)
    if let Some(a) = click {
        f.hit(rc, a);
    }
    let left = ctl(f, rc.right - th, (rc.top + rc.bottom) / 2);
    let (lx, lr) = (rc.left + th + indent, left - th);
    if desc.is_empty() {
        f.text(rect(lx, rc.top, lr, rc.bottom), label, fonts.body, pal.fg, card::LEFT_MID);
    } else {
        let top = rc.top + (h - th - sth) / 2;
        f.text(rect(lx, top, lr, top + th), label, fonts.body, pal.fg, card::LEFT_MID);
        f.text(rect(lx, top + th, lr, top + th + sth), desc, fonts.small, pal.dim, card::LEFT_MID);
    }
    y + h + th / 6
}

/// 卡片下面的灰字说明。窗口窄了自动折行, 按要折几行给高度 (不截成「…」)
fn hint(pal: &Pal, fonts: &Fonts, f: &mut Frame<Act>, x0: i32, x1: i32, y: i32, text: &str) -> i32 {
    // 按九成宽估行数: 英文按词折行, 实际会比按字宽硬算的多折一点
    let w = ((x1 - x0 - 2) * 9 / 10).max(1);
    let lines = ((obui::win::text_width(fonts.small, text) + w - 1) / w).max(1);
    let h = fonts.sth * lines + fonts.sth / 2;
    f.text(rect(x0 + 2, y + fonts.sth / 4, x1, y + h), text, fonts.small, pal.dim, card::WRAP);
    y + h + fonts.th / 2
}

/// 右对齐的按钮, 返回它的左边缘
#[allow(clippy::too_many_arguments)]
fn button(pal: &Pal, fonts: &Fonts, f: &mut Frame<Act>, right: i32, cy: i32, label: &str, a: Act, primary: bool, enabled: bool) -> i32 {
    let fh = fonts.th * 8 / 5;
    let w = card::button_w(fonts, label);
    card::button(f, pal, fonts, rect(right - w, cy - fh / 2, right, cy + fh / 2), label, a, primary, enabled);
    right - w
}

fn kind_name(k: Kind) -> &'static str {
    if k == Kind::Anthropic { "Anthropic" } else { "OpenAI 兼容" }
}

/// 窗口最小的客户区 (按字高): 再窄卡片里的输入框和按钮就挤不下了; 再矮就靠右边的滚动条
fn min_client(th: i32) -> (i32, i32) {
    (th * 36, th * 14)
}

/// 排出整页: 要画的东西 + 可点的区域, 外加四个输入框该摆在哪 (客户区坐标; 不在服务页时没用)。
/// 左边导航不动, 右边内容按 s.scroll 往上挪, 比窗口高就出滚动条
fn build(s: &State, cw: i32, ch: i32) -> (Frame<Act>, [RECT; 4], Vec<RECT>) {
    let (pal, fonts) = (&s.pal, &s.fonts);
    let th = fonts.th;
    let fh = th * 8 / 5; // 输入框类控件的高度
    let mut f = Frame::new(s.hot, s.down);
    let mut edits = [RECT::default(); 4];
    let mut icons = Vec::new();
    let cfg = config::get();

    let nav_w = th * 10;
    let current = match s.page {
        Page::General => 0,
        Page::Engines | Page::Service(_) => 1,
        Page::About => 2,
    };
    let mut y = th;
    for (i, (icon, label)) in NAV.iter().enumerate() {
        let item = rect(th / 2, y, nav_w, y + th * 9 / 4);
        card::nav_item(&mut f, pal, fonts, item, *icon, label, pal.fg, Act::Nav(i), current == i);
        y = item.bottom + th / 8;
    }

    // 内容最宽 50 个字高 (同 ObCleaner): 最大化时卡片不拉满屏, 不然标签和输入框隔着大半个屏幕
    let x0 = nav_w + th;
    let x1 = (cw - th).min(x0 + th * 50);
    // 服务页的输入框宽度: 窗口宽就 23 个字高, 窄了跟着缩 (左边要给「接口格式」这类标签留地方)
    let fw = (x1 - x0 - th * 8).clamp(th * 8, th * 23);
    let mut y = th - s.scroll;
    let end = match &s.page {
        Page::General => {
            y = group(pal, fonts, &mut f, x0, x1, y, "快捷键");
            let keys = [
                ("翻译窗口", "弹出翻译窗口，再按一下收起", cfg.hotkey),
                ("截图翻译", "框选屏幕上的文字，识别后放进翻译窗口翻译", cfg.ocr_hotkey),
                ("屏幕翻译", "框选屏幕上的文字，译成中文直接显示在原处", cfg.screen_hotkey),
            ];
            for (i, (label, desc, hk)) in keys.into_iter().enumerate() {
                let recording = s.recording == Some(i);
                let desc = if !recording && !app::hotkey_ok(i) { "这个快捷键被别的程序占用了，换一个" } else { desc };
                y = row(pal, fonts, &mut f, x0, x1, y, label, desc, None, |f, r, cy| {
                    // 框里三种样子: 有快捷键 = 名字 + 右边 ✕ (点了清除); 没有 = 「点击设置快捷键」; 录制中 = 「按键盘设置快捷键」
                    let b = rect(r - th * 12, cy - fh / 2, r, cy + fh / 2);
                    card::field(f, pal, th, b, Act::Hotkey(i));
                    let name = app::hotkey_text(hk);
                    let (text, col) = if recording {
                        ("按键盘设置快捷键", pal.accent)
                    } else if name.is_empty() {
                        ("点击设置快捷键", pal.dim)
                    } else {
                        (name.as_str(), pal.fg)
                    };
                    let mut text_rc = b;
                    if !recording && !name.is_empty() {
                        // ✕ 在框的右端, 后进可点区域表, 点它不会落到框上 (hit_at 倒着找)
                        let x = rect(b.right - fh, b.top, b.right, b.bottom);
                        let dot = rect(x.left + th / 4, x.top + th / 4, x.right - th / 4, x.bottom - th / 4);
                        f.rbox(dot, th as f32 * 0.2, f.state_fill(Act::ClearHotkey(i), None, pal.hover, pal.press), None);
                        f.glyph(x, 0xE711, fonts.icon_small, pal.dim); // Cancel ✕
                        f.hit(x, Act::ClearHotkey(i));
                        // 名字在 ✕ 左边那块里居中, 左右对称留出 ✕ 的宽度
                        text_rc = rect(b.left + fh, b.top, b.right - fh, b.bottom);
                    }
                    f.text(text_rc, text, fonts.body, col, card::CENTER_MID);
                    b.left
                });
            }
            y += th / 2;
            y = group(pal, fonts, &mut f, x0, x1, y, "翻译窗口");
            y = row(pal, fonts, &mut f, x0, x1, y, "字号", "原文和译文两个框里的字", None, |f, r, cy| {
                let b = rect(r - th * 6, cy - fh / 2, r, cy + fh / 2);
                card::field(f, pal, th, b, Act::FontSize);
                f.text(rect(b.left + th / 2, b.top, b.right - th * 3 / 2, b.bottom), &cfg.font_size.to_string(), fonts.body, pal.fg, card::LEFT_MID);
                f.glyph(rect(b.right - th * 3 / 2, b.top, b.right - th / 4, b.bottom), 0xE70D, fonts.icon_small, pal.dim); // 下箭头
                b.left
            });
            y += th / 2;
            y = group(pal, fonts, &mut f, x0, x1, y, "系统");
            row(pal, fonts, &mut f, x0, x1, y, "开机启动", "登录 Windows 后在托盘里待命", None, |f, r, cy| {
                let track = card::toggle(f, pal, th, r, cy, s.autostart, Act::Autostart);
                f.hit(rect(track.left - th / 2, cy - th, r, cy + th), Act::Autostart);
                track.left
            })
        }
        Page::Engines => {
            // 标题和「添加服务」在同一行, 不用滚到列表底下去找
            f.text(rect(x0 + 2, y, x1, y + fh), "翻译引擎", fonts.strong, pal.fg, card::LEFT_MID);
            button(pal, fonts, &mut f, x1, y + fh / 2, "添加服务", Act::Add, true, true);
            y += fh + th / 4;
            y = row(pal, fonts, &mut f, x0, x1, y, "Google", "内置，免费，不用 Key", None, |f, r, cy| {
                f.text(rect(r - th * 4, cy - th, r, cy + th), "内置", fonts.body, pal.dim, card::RIGHT_MID);
                r - th * 4
            });
            for (i, sv) in cfg.services.iter().enumerate() {
                let model = if sv.model.is_empty() { "还没填模型" } else { sv.model.as_str() };
                let mut desc = format!("{} · {model}", kind_name(sv.kind));
                if sv.key.is_empty() {
                    desc.push_str(" · 没填 Key");
                }
                y = row(pal, fonts, &mut f, x0, x1, y, &sv.name, &desc, Some(Act::Open(i)), |f, r, cy| {
                    f.glyph(rect(r - th, cy - th, r, cy + th), 0xE76C, fonts.icon_small, pal.dim); // 右箭头
                    r - th
                });
            }
            y += th / 3;
            let note = if cfg.services.is_empty() {
                "还没加 AI 服务。点「添加服务」，选 DeepSeek、OpenAI、Claude，或者任何 OpenAI 兼容的服务。"
            } else {
                "加好的服务会出现在翻译窗口的引擎下拉里。"
            };
            hint(pal, fonts, &mut f, x0, x1, y, note)
        }
        Page::Service(id) => {
            let Some(sv) = cfg.service(id) else { return (f, edits, icons) };
            // 返回箭头 + 「翻译引擎 › 名字」
            let back = rect(x0 - th / 4, y, x0 - th / 4 + fh, y + fh);
            f.rbox(back, th as f32 * 0.25, f.state_fill(Act::Back, None, pal.hover, pal.press), None);
            f.glyph(back, 0xE72B, fonts.icon_small, pal.fg);
            f.hit(back, Act::Back);
            f.text(rect(back.right + th / 3, y, x1, y + fh), &format!("翻译引擎  ›  {}", sv.name), fonts.strong, pal.fg, card::LEFT_MID);
            y += fh + th / 4;
            let field = |f: &mut Frame<Act>, slot: &mut RECT, r: i32, cy: i32| {
                let b = rect(r - fw, cy - fh / 2, r, cy + fh / 2);
                f.rbox(b, th as f32 * 0.25, Some(pal.field), Some(pal.line));
                // 真的输入框摆在画出来的框里面, 竖直居中
                *slot = rect(b.left + th / 2, cy - th / 2 - 1, b.right - th / 2, cy + th / 2 + 1);
                b.left
            };
            let [name, url, key, model] = &mut edits;
            y = row(pal, fonts, &mut f, x0, x1, y, "名称", "", None, |f, r, cy| field(f, name, r, cy));
            y = row(pal, fonts, &mut f, x0, x1, y, "接口格式", "", None, |f, r, cy| {
                let b = rect(r - fw, cy - fh / 2, r, cy + fh / 2);
                card::field(f, pal, th, b, Act::Kind);
                f.text(rect(b.left + th / 2, b.top, b.right - th * 3 / 2, b.bottom), kind_name(sv.kind), fonts.body, pal.fg, card::LEFT_MID);
                f.glyph(rect(b.right - th * 3 / 2, b.top, b.right - th / 4, b.bottom), 0xE70D, fonts.icon_small, pal.dim); // 下箭头
                b.left
            });
            y = row(pal, fonts, &mut f, x0, x1, y, "接口地址", "", None, |f, r, cy| field(f, url, r, cy));
            y = row(pal, fonts, &mut f, x0, x1, y, "API Key", "", None, |f, r, cy| {
                let left = field(f, key, r, cy);
                // 眼睛在框的右端, 输入框 (连同它自己的 ✕) 让到左边
                let x = rect(r - fh, cy - fh / 2, r, cy + fh / 2);
                let dot = rect(x.left + th / 4, x.top + th / 4, x.right - th / 4, x.bottom - th / 4);
                f.rbox(dot, th as f32 * 0.2, f.state_fill(Act::ShowKey, None, pal.hover, pal.press), None);
                f.glyph(x, if s.key_shown { 0xED1A } else { 0xE7B3 }, fonts.icon_small, pal.dim); // Hide / RedEye
                f.hit(x, Act::ShowKey);
                key.right = x.left;
                left
            });
            y = row(pal, fonts, &mut f, x0, x1, y, "模型", "", None, |f, r, cy| field(f, model, r, cy));
            // 按钮行: [测试] 结果 …… [删除]
            y += th / 3;
            let cy = y + fh / 2;
            let w = card::button_w(fonts, "测试中…");
            card::button(&mut f, pal, fonts, rect(x0, y, x0 + w, y + fh), if s.testing { "测试中…" } else { "测试" }, Act::Test, false, !s.testing);
            let del = button(pal, fonts, &mut f, x1, cy, "删除", Act::Delete, false, true);
            f.text(rect(x0 + w + th / 2, y, del - th / 2, y + fh), &s.test, fonts.small, pal.dim, card::LEFT_MID);
            y += fh + th / 2;
            hint(pal, fonts, &mut f, x0, x1, y, "DeepSeek、OpenAI、本机的模型 (Ollama 等) 都选「OpenAI 兼容」，Claude 选「Anthropic」。")
        }
        Page::About => {
            y = group(pal, fonts, &mut f, x0, x1, y, "关于");
            let about = format!("{} {}", app::NAME, env!("CARGO_PKG_VERSION"));
            let desc = s.update.clone().unwrap_or_else(|| "中英互译 · 截图翻译 · 朗读".to_string());
            // 图标的位置: 卡片左边, 两个字高见方; 文字往右让出 indent
            let icon = |cy: i32| rect(x0 + th, cy - th, x0 + th * 3, cy + th);
            let indent = th * 5 / 2;
            y = row_indent(pal, fonts, &mut f, x0, x1, y, indent, &about, &desc, None, |f, r, cy| {
                icons.push(icon(cy));
                let l = button(pal, fonts, f, r, cy, "GitHub", Act::Repo, false, true);
                if s.newer {
                    button(pal, fonts, f, l - th / 2, cy, "下载", Act::Download, true, true)
                } else {
                    button(pal, fonts, f, l - th / 2, cy, if s.checking { "正在检查…" } else { "检查更新" }, Act::Update, false, !s.checking)
                }
            });
            y += th / 2;
            y = group(pal, fonts, &mut f, x0, x1, y, "效率搭档");
            for (i, (name, _, desc)) in SIBLINGS.iter().enumerate() {
                y = row_indent(pal, fonts, &mut f, x0, x1, y, indent, name, desc, None, |f, r, cy| {
                    icons.push(icon(cy));
                    button(pal, fonts, f, r, cy, "官网", Act::Site(i), false, true)
                });
            }
            y
        }
    };
    f.content_h = end + s.scroll + th / 2;
    card::scrollbar(&mut f, pal, th, cw, ch, s.scroll, s.thumb_hot || s.thumb_drag.is_some());
    (f, edits, icons)
}

/// 服务页的四个输入框摆到这一刻排版算出来的位置 (换页、滚动、改窗口大小之后都要调)
fn place_edits() {
    let Some((true, edits, rects)) = with(|s| {
        let rc = client_rect(s.hwnd);
        (matches!(s.page, Page::Service(_)), s.edits, build(s, rc.right, rc.bottom).1)
    }) else {
        return;
    };
    for (e, r) in edits.iter().zip(rects) {
        move_window(*e, r.left, r.top, r.right - r.left, r.bottom - r.top);
    }
}

/// 往下滚 dy 像素 (0 = 只把位置夹回范围里, 改窗口大小之后用)
fn scroll_by(hwnd: HWND, dy: i32) {
    let ch = client_rect(hwnd).bottom;
    if with(|s| {
        let v = (s.scroll + dy).clamp(0, (s.content_h - ch).max(0));
        std::mem::replace(&mut s.scroll, v) != v
    }) == Some(true)
    {
        place_edits();
        invalidate(hwnd);
    }
}

/// 换页 / 刚打开: 服务页把值填进输入框并摆好, 别的页把输入框藏起来
fn show_page(hwnd: HWND) {
    let Some((page, edits)) = with(|s| (s.page.clone(), s.edits)) else { return };
    let cfg = config::get();
    let sv = match &page {
        Page::Service(id) => cfg.service(id),
        _ => None,
    };
    if let Some(sv) = sv {
        for (i, v) in [&sv.name, &sv.base_url, &sv.key, &sv.model].into_iter().enumerate() {
            set_text(edits[i], v);
        }
        place_edits();
    }
    for e in edits {
        show(e, sv.is_some());
    }
    invalidate(hwnd);
}

/// 把输入框里的值存进配置 (在服务页、而且有变化才存)
fn commit() {
    let Some((Page::Service(id), edits)) = with(|s| (s.page.clone(), s.edits)) else { return };
    let [name, base_url, key, model] = edits.map(|e| get_text(e).trim().to_string());
    let cfg = config::get();
    let Some(old) = cfg.service(&id) else { return };
    // 名字清空了: 不存空名字 (下拉里会是一个空行), 留原来的
    let name = if name.is_empty() { old.name.clone() } else { name };
    if old.name != name || old.base_url != base_url || old.key != key || old.model != model {
        config::update(|c| {
            if let Some(sv) = c.service_mut(&id) {
                (sv.name, sv.base_url, sv.key, sv.model) = (name, base_url, key, model);
            }
        });
        app::config_changed();
    }
}

fn goto(hwnd: HWND, page: Page) {
    commit();
    with(|s| {
        s.page = page;
        s.test.clear();
        s.scroll = 0; // 换页从顶上看起
    });
    show_key(false);
    show_page(hwnd);
}

/// API Key 显示原文 / 变回圆点
fn show_key(on: bool) {
    let Some(edit) = with(|s| {
        s.key_shown = on;
        s.edits[E_KEY]
    }) else {
        return;
    };
    send(edit, EM_SETPASSWORDCHAR, if on { 0 } else { '●' as usize }, 0);
    invalidate(edit); // 这条消息自己不重画
}

fn stop_recording(hwnd: HWND) {
    if with(|s| s.recording.take()).flatten().is_some() {
        app::register_hotkeys();
        invalidate(hwnd);
    }
}

/// 在鼠标处弹一个菜单: (显示的字), checked = 打勾的下标; 返回选中的下标
fn menu_at_cursor(hwnd: HWND, items: &[&str], checked: Option<usize>) -> Option<usize> {
    let list: Vec<(usize, &str, bool)> = items.iter().enumerate().map(|(i, t)| (i + 1, *t, true)).collect();
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    card::popup_menu(hwnd, rect(pt.x, pt.y, pt.x, pt.y), false, &list, checked.map_or(0, |c| c + 1)).checked_sub(1)
}

fn current_service() -> Option<String> {
    match with(|s| s.page.clone())? {
        Page::Service(id) => Some(id),
        _ => None,
    }
}

/// 后台干一件事, 做完把结果装箱投回设置窗口
fn spawn_post<T: Send + 'static>(hwnd: HWND, msg: u32, work: impl FnOnce() -> T + Send + 'static) {
    let target = hwnd.0 as isize;
    std::thread::spawn(move || {
        let ptr = Box::into_raw(Box::new(work()));
        // 窗口已经关了: 自己收回来
        if unsafe { PostMessageW(Some(HWND(target as *mut _)), msg, WPARAM(0), LPARAM(ptr as isize)) }.is_err() {
            drop(unsafe { Box::from_raw(ptr) });
        }
    });
}

/// "v1.2.3" / "1.2.3" → (1, 2, 3)
fn version(s: &str) -> (u32, u32, u32) {
    let mut it = s.trim().trim_start_matches(['v', 'V']).split('.').map(|x| x.trim().parse::<u32>().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0))
}

fn act(hwnd: HWND, a: Act) {
    match a {
        Act::Nav(i) => goto(hwnd, [Page::General, Page::Engines, Page::About][i].clone()),
        Act::Hotkey(i) => {
            // 先全松开: 不然按下现在的快捷键来的是 WM_HOTKEY
            app::suspend_hotkeys();
            with(|s| s.recording = Some(i));
            unsafe {
                let _ = SetFocus(Some(hwnd));
            }
        }
        Act::ClearHotkey(i) => {
            config::update(|c| *c.hotkeys()[i] = 0);
            app::register_hotkeys(); // 系统里注册着的那个也松开
        }
        Act::Autostart => {
            let on = !config::autostart();
            config::set_autostart(on);
            with(|s| s.autostart = config::autostart());
        }
        Act::Add => {
            let labels: Vec<&str> = PRESETS.iter().map(|p| p.0).collect();
            let Some(i) = menu_at_cursor(hwnd, &labels, None) else { return };
            let mut id = String::new();
            config::update(|c| id = c.add_service(i));
            app::config_changed();
            goto(hwnd, Page::Service(id));
            // 光标放到要填的地方: 预设填好了地址就填 Key, 没填地址 (其他兼容服务) 就先填地址
            let edits = with(|s| s.edits).unwrap_or_default();
            let target = if PRESETS[i].2.is_empty() { edits[E_URL] } else { edits[E_KEY] };
            unsafe {
                let _ = SetFocus(Some(target));
            }
        }
        Act::Open(i) => {
            if let Some(sv) = config::get().services.get(i) {
                goto(hwnd, Page::Service(sv.id.clone()));
            }
        }
        Act::Back => goto(hwnd, Page::Engines),
        Act::FontSize => {
            let sizes = config::FONT_SIZES;
            let labels = sizes.map(|n| n.to_string()); // 只写数字, 同 Word 的字号框
            let now = config::get().font_size;
            if let Some(i) = menu_at_cursor(hwnd, &labels.each_ref().map(String::as_str), sizes.iter().position(|n| *n == now)) {
                config::update(|c| c.font_size = sizes[i]);
                app::config_changed();
                invalidate(hwnd);
            }
        }
        Act::Kind => {
            let Some(id) = current_service() else { return };
            commit();
            let now = config::get().service(&id).map_or(Kind::OpenAi, |s| s.kind);
            let kinds = [Kind::OpenAi, Kind::Anthropic];
            if let Some(i) = menu_at_cursor(hwnd, &kinds.map(kind_name), kinds.iter().position(|k| *k == now)) {
                config::update(|c| {
                    if let Some(sv) = c.service_mut(&id) {
                        sv.kind = kinds[i];
                    }
                });
                app::config_changed();
            }
        }
        Act::ShowKey => {
            show_key(!with(|s| s.key_shown).unwrap_or(false));
            invalidate(hwnd);
        }
        Act::Test => {
            let Some(id) = current_service() else { return };
            commit();
            let Some(sv) = config::get().service(&id).cloned() else { return };
            with(|s| {
                s.testing = true;
                s.test.clear();
            });
            let engine = Engine { kind: sv.kind, base_url: sv.base_url, key: sv.key, model: sv.model };
            spawn_post(hwnd, WM_APP_TEST, move || (id, app::test(&engine)));
        }
        Act::Delete => {
            let Some(id) = current_service() else { return };
            let name = config::get().service(&id).map(|s| s.name.clone()).unwrap_or_default();
            let ask = HSTRING::from(format!("删除「{name}」？"));
            if unsafe { obui::taskdlg::msgbox(Some(hwnd), &ask, &HSTRING::from("ObTrans"), MB_YESNO | MB_ICONWARNING) } != IDYES {
                return;
            }
            // 先离开这一页再删 (离开时会存输入框, 删在后面才删得干净)
            goto(hwnd, Page::Engines);
            config::update(|c| c.remove_service(&id));
            app::config_changed();
        }
        Act::Repo => obui::taskdlg::open_url(REPO_URL),
        Act::Download => obui::taskdlg::open_url(RELEASES_URL),
        Act::Site(i) => obui::taskdlg::open_url(SIBLINGS[i].1),
        Act::Update => {
            with(|s| s.checking = true);
            spawn_post(hwnd, WM_APP_UPDATE, || {
                let tag = crate::http::get(RELEASES_API).ok().filter(|(status, _)| *status == 200).and_then(|(_, body)| serde_json::from_str::<serde_json::Value>(&body).ok()?["tag_name"].as_str().map(str::to_string));
                match tag {
                    Some(t) if version(&t) > version(env!("CARGO_PKG_VERSION")) => (format!("有新版本 {t}：下载后退出 ObTrans，替换 obtrans.exe 即可"), true),
                    Some(_) => ("已经是最新版本".to_string(), false),
                    None => ("检查更新失败，请稍后再试".to_string(), false),
                }
            });
        }
    }
    invalidate(hwnd);
}

/// obui 的显示列表画不了图标: 先整张画到内存位图, 盖上图标再一次贴出去 (直接往窗口上补画, 鼠标一动就闪)。
/// 第 i 个图标是 build.rs 编进去的资源号 i + 1: 1 是 ObTrans 自己, 后面是效率搭档
fn render_with_icons(hdc: HDC, rc: &RECT, ops: &[card::Op], icons: &[RECT], bg: COLORREF, rt: &mut Option<ID2D1DCRenderTarget>) {
    unsafe {
        let mem = CreateCompatibleDC(Some(hdc));
        let bmp = CreateCompatibleBitmap(hdc, rc.right, rc.bottom);
        let old = SelectObject(mem, bmp.into());
        card::render(mem, rc, ops, bg, rt);
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        for (i, r) in icons.iter().enumerate() {
            let size = r.right - r.left;
            if let Ok(h) = LoadImageW(Some(hinst.into()), PCWSTR((i + 1) as *const u16), IMAGE_ICON, size, size, LR_DEFAULTCOLOR) {
                let _ = DrawIconEx(mem, r.left, r.top, HICON(h.0), size, size, 0, None, DI_NORMAL);
                let _ = DestroyIcon(HICON(h.0));
            }
        }
        let _ = BitBlt(hdc, 0, 0, rc.right, rc.bottom, Some(mem), 0, 0, SRCCOPY);
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let (x, y) = ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
    let recording = || with(|s| s.recording).flatten();
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let rc = client_rect(hwnd);
            if let Some(((frame, _, icons), bg, mut rt)) = with(|s| (build(s, rc.right, rc.bottom), s.pal.win, s.rt.take())) {
                if icons.is_empty() {
                    card::render(hdc, &rc, &frame.ops, bg, &mut rt);
                } else {
                    render_with_icons(hdc, &rc, &frame.ops, &icons, bg, &mut rt);
                }
                with(|s| {
                    s.rt = rt;
                    s.hits = frame.hits;
                    s.content_h = frame.content_h;
                    s.thumb = frame.thumb;
                });
            }
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1), // 整张都是自己画的, 不擦 (不闪)
        WM_SIZE => {
            // 内容总高跟着宽度变 (卡片里的字会折行之类): 先重排一次拿到新的总高, 再把滚动位置夹回范围
            let rc = client_rect(hwnd);
            if let Some(h) = with(|s| build(s, rc.right, rc.bottom).0.content_h) {
                with(|s| s.content_h = h);
            }
            scroll_by(hwnd, 0);
            place_edits();
            invalidate(hwnd);
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            if let Some(th) = with(|s| s.fonts.th) {
                let (w, h) = min_client(th);
                let mut rc = rect(0, 0, w, h);
                unsafe {
                    let _ = AdjustWindowRectEx(&mut rc, WS_OVERLAPPEDWINDOW, false, WINDOW_EX_STYLE(0));
                    let mmi = &mut *(lp.0 as *mut MINMAXINFO);
                    mmi.ptMinTrackSize = POINT { x: rc.right - rc.left, y: rc.bottom - rc.top };
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let notches = (wp.0 >> 16) as u16 as i16 as i32;
            let th = with(|s| s.fonts.th).unwrap_or(16);
            scroll_by(hwnd, -notches * th * 3 / WHEEL_DELTA as i32);
            LRESULT(0)
        }
        // ── 拖滚动条的滑块 ──
        WM_LBUTTONDOWN if with(|s| s.thumb.is_some_and(|t| card::inside(&t, x, y))) == Some(true) => {
            with(|s| s.thumb_drag = Some((y, s.scroll)));
            unsafe { SetCapture(hwnd) };
            invalidate(hwnd);
            LRESULT(0)
        }
        WM_MOUSEMOVE if with(|s| s.thumb_drag.is_some()) == Some(true) => {
            let ch = client_rect(hwnd).bottom;
            // 滑块挪 1 像素 = 内容挪多少: 跟 card::scrollbar 画滑块用的是同一套算法
            let target = with(|s| {
                let (y0, scroll0) = s.thumb_drag?;
                let th = s.fonts.th;
                let track = ch - th;
                let thumb_h = (track * ch / s.content_h.max(1)).max(th * 2);
                let max = s.content_h - ch;
                Some(scroll0 + (y - y0) * max / (track - thumb_h).max(1))
            })
            .flatten();
            if let Some(t) = target {
                let now = with(|s| s.scroll).unwrap_or(0);
                scroll_by(hwnd, t - now);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP if with(|s| s.thumb_drag.is_some()) == Some(true) => {
            unsafe {
                let _ = ReleaseCapture();
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            if with(|s| s.thumb_drag.take()).flatten().is_some() {
                invalidate(hwnd);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            // 鼠标在滑块上: 滑块加粗
            let on_thumb = with(|s| s.thumb.is_some_and(|t| card::inside(&t, x, y))).unwrap_or(false);
            if with(|s| std::mem::replace(&mut s.thumb_hot, on_thumb) != on_thumb) == Some(true) {
                invalidate(hwnd);
            }
            let a = with(|s| card::hit_at(&s.hits, x, y)).flatten();
            if with(|s| std::mem::replace(&mut s.hot, a) != a) == Some(true) {
                let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                unsafe {
                    let _ = TrackMouseEvent(&mut tme);
                }
                invalidate(hwnd);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with(|s| {
                s.hot = None;
                s.thumb_hot = false;
            });
            invalidate(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let a = with(|s| card::hit_at(&s.hits, x, y)).flatten();
            // 录快捷键时点了别处 = 不录了
            if recording().is_some_and(|i| a != Some(Act::Hotkey(i))) {
                stop_recording(hwnd);
            }
            with(|s| s.down = a);
            unsafe {
                // 焦点从输入框里拿出来 (点空白处就算输完了)
                let _ = SetFocus(Some(hwnd));
                SetCapture(hwnd);
            }
            commit();
            invalidate(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            unsafe {
                let _ = ReleaseCapture();
            }
            let a = with(|s| card::hit_at(&s.hits, x, y)).flatten();
            let down = with(|s| s.down.take()).flatten();
            match a {
                Some(a) if down == Some(a) => act(hwnd, a),
                _ => invalidate(hwnd),
            }
            LRESULT(0)
        }
        // ── 录快捷键: 焦点在窗口自己身上, 按键直接来这 ──
        WM_GETDLGCODE if recording().is_some() => LRESULT(DLGC_WANTALLKEYS as isize),
        WM_KEYDOWN | WM_SYSKEYDOWN if recording().is_some() => {
            let vk = wp.0 as u32 & 0xFF;
            // 只按着修饰键 (Shift / Ctrl / Alt / Win): 接着等
            if matches!(vk, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5) {
                return LRESULT(0);
            }
            let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
            let mut mods = 0u32;
            for (k, bit) in [(VK_CONTROL, MOD_CONTROL), (VK_MENU, MOD_ALT), (VK_SHIFT, MOD_SHIFT), (VK_LWIN, MOD_WIN), (VK_RWIN, MOD_WIN)] {
                if down(k) {
                    mods |= bit.0;
                }
            }
            let hk = match VIRTUAL_KEY(vk as u16) {
                VK_ESCAPE if mods == 0 => None,
                VK_BACK | VK_DELETE if mods == 0 => Some(0),
                // 全局快捷键得带 Ctrl / Alt / Win, 或者是 F 键: 光一个字母会把正常打字劫走
                _ if mods & (MOD_CONTROL.0 | MOD_ALT.0 | MOD_WIN.0) != 0 || (0x70..=0x87).contains(&vk) => Some(mods << 8 | vk),
                _ => return LRESULT(0),
            };
            if let (Some(hk), Some(i)) = (hk, recording()) {
                config::update(|c| *c.hotkeys()[i] = hk);
            }
            stop_recording(hwnd);
            LRESULT(0)
        }
        // 录的时候按键带出来的字符 / Alt 组合的系统菜单提示音: 都不要
        WM_CHAR | WM_SYSCHAR | WM_SYSKEYUP if recording().is_some() => LRESULT(0),
        WM_KILLFOCUS => {
            stop_recording(hwnd);
            LRESULT(0)
        }
        WM_COMMAND => {
            match (wp.0 & 0xFFFF) as i32 {
                1 => {
                    // 输入框里按 Enter: 存, 标题 / 列表跟着变
                    commit();
                    invalidate(hwnd);
                }
                2 => unsafe {
                    // Esc
                    let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                },
                _ => {}
            }
            LRESULT(0)
        }
        WM_APP_TEST => {
            let (id, result) = *unsafe { Box::from_raw(lp.0 as *mut (String, Result<Translation, String>)) };
            with(|s| s.testing = false);
            invalidate(hwnd);
            // 测完时已经不在这个服务的页上了: 结果不用看了
            if current_service().as_deref() != Some(id.as_str()) {
                return LRESULT(0);
            }
            match result {
                Ok(t) => {
                    let first = t.text.lines().next().unwrap_or_default().to_string();
                    with(|s| s.test = format!("成功：hello → {first}"));
                }
                // 出错的原因可能很长 (服务商返回的原话), 一行放不下: 弹出来给全
                Err(e) => unsafe {
                    obui::taskdlg::msgbox(Some(hwnd), &HSTRING::from(e), &HSTRING::from("测试没通过"), MB_OK | MB_ICONWARNING);
                },
            }
            LRESULT(0)
        }
        WM_APP_UPDATE => {
            let (msg, newer) = *unsafe { Box::from_raw(lp.0 as *mut (String, bool)) };
            with(|s| {
                s.checking = false;
                s.update = Some(msg);
                s.newer = newer;
            });
            invalidate(hwnd);
            LRESULT(0)
        }
        WM_CTLCOLOREDIT => {
            let Some((fg, bg)) = with(|s| (s.pal.fg, s.pal.field)) else { return unsafe { DefWindowProcW(hwnd, msg, wp, lp) } };
            unsafe {
                SetTextColor(HDC(wp.0 as *mut _), fg);
                SetBkColor(HDC(wp.0 as *mut _), bg);
            }
            LRESULT(ctl_brush(bg).0 as isize)
        }
        // 切去别的窗口 (比如回翻译窗口试一下): 先把输入框里的存了
        WM_ACTIVATE if wp.0 & 0xFFFF == 0 => {
            commit();
            LRESULT(0)
        }
        WM_CLOSE => {
            commit();
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            // 先把状态拿出来再放掉 (字体在这时删)
            let st = STATE.with(|s| s.borrow_mut().take());
            if st.is_some_and(|s| s.recording.is_some()) {
                app::register_hotkeys();
            }
            app::settings_closed();
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}
