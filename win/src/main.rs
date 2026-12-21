#![windows_subsystem = "windows"]
//! ObTrans: 中英翻译小工具。按快捷键弹出窗口, 输入单词或长文出译文; 截图框选文字直接翻译; 能朗读。
//!
//! 常驻托盘。`--tray` = 启动时不弹窗口 (开机启动用)。

mod app;
mod config;
mod http;
mod inplace;
mod ocr;
mod selection;
mod settings;
mod tts;

/// 复制按钮点了以后显示成勾多久 (毫秒), 再变回复制图标。所有复制按钮都用它 (B哥 2026-12-20 定 1 秒, ob 系列统一)
const COPIED_MS: u32 = 1_000;

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, LPARAM, WPARAM};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};
use windows::core::w;

fn main() {
    // 截图翻译的识别进程: 认一张图就退 (为什么单开进程见 ocr::recognize_in_child)
    if std::env::args().any(|a| a == ocr::CHILD_ARG) {
        std::process::exit(ocr::child_main());
    }
    let tray_only = std::env::args().any(|a| a == "--tray");
    // 只跑一个: 已经开着就让它把窗口亮出来, 自己退出
    let _mutex = unsafe { CreateMutexW(None, true, w!("Local\\ObTransSingleInstance")) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        if !tray_only && let Ok(h) = unsafe { FindWindowW(app::CLS, None) } {
            unsafe {
                let _ = PostMessageW(Some(h), app::WM_APP_SHOW, WPARAM(0), LPARAM(0));
            }
        }
        return;
    }
    install_logger();
    app::run_app(!tray_only);
}

/// 日志写到 `%APPDATA%\ObTrans\obtrans.log` (排查问题用: 只记步骤、耗时、长度, 不记翻译的文字)。
/// 超过 1 MB 就在启动时清掉重来
struct FileLog(std::sync::Mutex<Option<std::fs::File>>);

impl log::Log for FileLog {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, r: &log::Record) {
        use std::io::Write;
        let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        if let Some(f) = self.0.lock().ok().as_mut().and_then(|g| g.as_mut()) {
            let _ = writeln!(f, "{:02}-{:02} {:02}:{:02}:{:02}.{:03} [{}] {}", t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds, r.level(), r.args());
        }
    }
    fn flush(&self) {}
}

fn install_logger() {
    let path = config::dir().join("obtrans.log");
    let _ = std::fs::create_dir_all(config::dir());
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 1 << 20) {
        let _ = std::fs::remove_file(&path);
    }
    let file = std::fs::OpenOptions::new().create(true).append(true).open(&path).ok();
    let logger: &'static FileLog = Box::leak(Box::new(FileLog(std::sync::Mutex::new(file))));
    if log::set_logger(logger).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
    log::info!("start: obtrans {} (pid {})", env!("CARGO_PKG_VERSION"), std::process::id());
}
