#![windows_subsystem = "windows"]
//! ObTrans: 中英翻译小工具。按快捷键弹出窗口, 输入单词或长文出译文; 截图框选文字直接翻译; 能朗读。
//!
//! 常驻托盘。`--tray` = 启动时不弹窗口 (开机启动用)。

mod app;
mod config;
mod http;
mod ocr;
mod settings;
mod tts;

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
    app::run_app(!tray_only);
}
