//! 朗读: 系统自带的语音 (SAPI), 离线。只在主线程用。

use std::cell::RefCell;

use obtrans_core::Lang;
use windows::Win32::Media::Speech::{ISpVoice, SPF_ASYNC, SPF_IS_XML, SPF_PURGEBEFORESPEAK, SPRS_DONE, SPVOICESTATUS, SpVoice};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::core::PCWSTR;

thread_local! {
    static VOICE: RefCell<Option<ISpVoice>> = const { RefCell::new(None) };
}

fn with_voice<R>(f: impl FnOnce(&ISpVoice) -> R) -> Option<R> {
    VOICE.with(|v| {
        let mut v = v.borrow_mut();
        if v.is_none() {
            *v = unsafe { CoCreateInstance(&SpVoice, None, CLSCTX_ALL) }.ok();
        }
        v.as_ref().map(f)
    })
}

fn speaking() -> bool {
    with_voice(|v| {
        let mut st = SPVOICESTATUS::default();
        // 0 = 排着队还没出声 (第一次要等引擎起来, 实测近一秒), 2 = 正在读, 1 = 读完了: 前两种都算「在读」
        unsafe { v.GetStatus(&mut st, std::ptr::null_mut()) }.is_ok() && st.dwRunningState != SPRS_DONE.0 as u32
    })
    .unwrap_or(false)
}

/// 读 text; 正在读的时候再点 = 停。返回 false = 系统里没有语音引擎
pub fn toggle(text: &str, lang: Lang) -> bool {
    if speaking() {
        stop();
        return true;
    }
    // <lang langid>: 让 SAPI 自己挑一个会这种语言的声音 (804 = 简体中文, 409 = 美式英语), 不用自己枚举
    let escaped = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let xml = obui::win::wide(&format!("<lang langid=\"{}\">{escaped}</lang>", if lang == Lang::Zh { "804" } else { "409" }));
    with_voice(|v| unsafe { v.Speak(PCWSTR(xml.as_ptr()), (SPF_ASYNC.0 | SPF_PURGEBEFORESPEAK.0 | SPF_IS_XML.0) as u32, None) }.is_ok()).unwrap_or(false)
}

pub fn stop() {
    VOICE.with(|v| {
        if let Some(v) = v.borrow().as_ref() {
            unsafe {
                let _ = v.Speak(PCWSTR::null(), (SPF_ASYNC.0 | SPF_PURGEBEFORESPEAK.0) as u32, None);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 真的出声 (半秒), 所以平时不跑: `cargo test -p obtrans speaks -- --ignored`
    #[test]
    #[ignore]
    fn speaks_and_stops() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        }
        assert!(!speaking(), "还没读过, 不该算在读");
        for (text, lang) in [("Hello <world> & friends, this is a long enough sentence.", Lang::En), ("你好，这是一句足够长的中文朗读测试。", Lang::Zh)] {
            assert!(toggle(text, lang), "没有语音引擎?");
            std::thread::sleep(std::time::Duration::from_millis(250));
            assert!(speaking(), "{text}: 应该正在读");
            assert!(toggle(text, lang)); // 再点一下 = 停
            std::thread::sleep(std::time::Duration::from_millis(150));
            assert!(!speaking(), "{text}: 应该停了");
        }
    }
}
