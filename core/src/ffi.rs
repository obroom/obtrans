//! C 接口, 给 Mac 的 Swift 壳用 (头文件: mac/Sources/CObTrans/include/obtrans.h)。
//!
//! 进出都是 UTF-8 的 C 字符串, 结构化的数据走 JSON: 这样接口只有几个函数, Swift 那边不用对结构体布局。
//! 返回的字符串要用 [`obtrans_free`] 还回来。

use std::ffi::{CStr, CString, c_char};

use crate::{Engine, Kind, Lang};

/// 空指针 / 不是 UTF-8 → 空串
unsafe fn arg<'a>(p: *const c_char) -> &'a str {
    if p.is_null() {
        return "";
    }
    unsafe { CStr::from_ptr(p) }.to_str().unwrap_or("")
}

fn ret(s: String) -> *mut c_char {
    // C 字符串里不能有 NUL
    CString::new(s.replace('\0', "")).unwrap_or_default().into_raw()
}

fn lang(s: &str) -> Lang {
    if s == "zh" { Lang::Zh } else { Lang::En }
}

/// 原文的语言: "zh" 或 "en"
///
/// # Safety
/// 字符串参数 (这里和下面几个函数一样) 要么是空指针, 要么指向以 NUL 结尾、调用期间不被改动的 C 字符串
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obtrans_detect(text: *const c_char) -> *mut c_char {
    ret(if crate::detect(unsafe { arg(text) }) == Lang::Zh { "zh" } else { "en" }.to_string())
}

/// engine_json = `{"kind": "google" | "openai" | "anthropic", "base_url", "key", "model"}`, from = "zh" | "en"。
/// 返回 `[{"url", "headers": [[名, 值], ...], "body", "timeout": 最多等几秒}, ...]`, 全是 POST, 按顺序发; engine_json 不对返回 `[]`
///
/// # Safety
/// 同 [`obtrans_detect`]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obtrans_requests(engine_json: *const c_char, text: *const c_char, from: *const c_char) -> *mut c_char {
    let reqs = match serde_json::from_str::<Engine>(unsafe { arg(engine_json) }) {
        Ok(e) => crate::requests(&e, unsafe { arg(text) }, lang(unsafe { arg(from) })),
        Err(_) => Vec::new(),
    };
    ret(serde_json::to_string(&reqs).unwrap_or_else(|_| "[]".to_string()))
}

/// 解析一个响应。返回 `{"text", "dict"}`, 出错返回 `{"error": "给用户看的原因"}`
///
/// # Safety
/// 同 [`obtrans_detect`]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obtrans_parse(kind: *const c_char, status: i32, body: *const c_char) -> *mut c_char {
    let out = match serde_json::from_value::<Kind>(serde_json::Value::from(unsafe { arg(kind) })) {
        Ok(k) => match crate::parse(k, status.clamp(0, u16::MAX as i32) as u16, unsafe { arg(body) }) {
            Ok(t) => serde_json::to_string(&t).unwrap_or_default(),
            Err(e) => serde_json::json!({ "error": e }).to_string(),
        },
        Err(_) => serde_json::json!({ "error": "unknown engine kind" }).to_string(),
    };
    ret(out)
}

/// 屏幕翻译的请求 (一行进一行出, 一律译成中文), 返回同 [`obtrans_requests`]
///
/// # Safety
/// 同 [`obtrans_detect`]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obtrans_line_requests(engine_json: *const c_char, text: *const c_char) -> *mut c_char {
    let reqs = match serde_json::from_str::<Engine>(unsafe { arg(engine_json) }) {
        Ok(e) => crate::line_requests(&e, unsafe { arg(text) }),
        Err(_) => Vec::new(),
    };
    ret(serde_json::to_string(&reqs).unwrap_or_else(|_| "[]".to_string()))
}

/// OCR 的行按位置归成段。lines_json = `[{"text", "x", "y", "w", "h"}, ...]` (像素, 左上角原点);
/// 返回 `[{"text", "x", "y", "w", "h", "line_h", "lines"}, ...]`, lines_json 不对返回 `[]`
///
/// # Safety
/// 同 [`obtrans_detect`]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obtrans_blocks(lines_json: *const c_char) -> *mut c_char {
    #[derive(serde::Deserialize)]
    struct L {
        text: String,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    }
    let lines: Vec<crate::OcrLine> = serde_json::from_str::<Vec<L>>(unsafe { arg(lines_json) })
        .unwrap_or_default()
        .into_iter()
        .map(|l| crate::OcrLine { text: l.text, x: l.x, y: l.y, w: l.w, h: l.h })
        .collect();
    let out: Vec<serde_json::Value> = crate::blocks(&lines)
        .into_iter()
        .map(|b| serde_json::json!({ "text": b.text, "x": b.x, "y": b.y, "w": b.w, "h": b.h, "line_h": b.line_h, "lines": b.lines }))
        .collect();
    ret(serde_json::Value::from(out).to_string())
}

/// OCR 的多行结果合并成段落
///
/// # Safety
/// 同 [`obtrans_detect`]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obtrans_merge_lines(text: *const c_char) -> *mut c_char {
    ret(crate::merge_lines(unsafe { arg(text) }))
}

/// 原文是一个英文单词时, 查音标的请求 `{"url", "headers", "body", "timeout"}` (POST); 不是单词返回空串
///
/// # Safety
/// 同 [`obtrans_detect`]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obtrans_phonetic_request(text: *const c_char) -> *mut c_char {
    ret(crate::phonetic_request(unsafe { arg(text) }).and_then(|r| serde_json::to_string(&r).ok()).unwrap_or_default())
}

/// 音标请求的响应 → 「英 /…/   美 /…/」; 查不到返回空串
///
/// # Safety
/// 同 [`obtrans_detect`]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obtrans_parse_phonetic(status: i32, body: *const c_char) -> *mut c_char {
    ret(crate::parse_phonetic(status.clamp(0, u16::MAX as i32) as u16, unsafe { arg(body) }).unwrap_or_default())
}

/// 还回上面几个函数返回的字符串
///
/// # Safety
/// s 是空指针, 或者是上面几个函数返回、还没还过的那个指针 (每个只能还一次)
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obtrans_free(s: *mut c_char) {
    if !s.is_null() {
        drop(unsafe { CString::from_raw(s) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(f: impl FnOnce() -> *mut c_char) -> String {
        let p = f();
        let s = unsafe { arg(p) }.to_string();
        unsafe { obtrans_free(p) };
        s
    }

    #[test]
    fn round_trip_through_c_strings() {
        let c = |s: &str| CString::new(s).unwrap();
        assert_eq!(call(|| unsafe { obtrans_detect(c("你好").as_ptr()) }), "zh");
        let reqs = call(|| unsafe { obtrans_requests(c(r#"{"kind":"google"}"#).as_ptr(), c("hi").as_ptr(), c("en").as_ptr()) });
        let v: serde_json::Value = serde_json::from_str(&reqs).unwrap();
        assert_eq!(v[0]["body"], "q=hi");
        assert_eq!(v[0]["headers"][0][0], "Content-Type");
        assert_eq!(call(|| unsafe { obtrans_requests(c("nonsense").as_ptr(), c("hi").as_ptr(), c("en").as_ptr()) }), "[]");
        let parsed = call(|| unsafe { obtrans_parse(c("openai").as_ptr(), 200, c(r#"{"choices":[{"message":{"content":"你好"}}]}"#).as_ptr()) });
        assert_eq!(parsed, r#"{"text":"你好","dict":""}"#);
        assert!(call(|| unsafe { obtrans_parse(c("openai").as_ptr(), 500, std::ptr::null()) }).contains("error"));
        let lr = call(|| unsafe { obtrans_line_requests(c(r#"{"kind":"google"}"#).as_ptr(), c("a\nb").as_ptr()) });
        assert!(lr.contains("sl=auto&tl=zh-CN"), "{lr}");
        let lines = r#"[{"text":"File","x":0,"y":0,"w":40,"h":20},{"text":"Edit","x":0,"y":30,"w":40,"h":20}]"#;
        let b: serde_json::Value = serde_json::from_str(&call(|| unsafe { obtrans_blocks(c(lines).as_ptr()) })).unwrap();
        assert_eq!((b[0]["text"].as_str(), b[1]["y"].as_f64(), b[1]["lines"].as_u64()), (Some("File"), Some(30.0), Some(1)));
        assert_eq!(call(|| unsafe { obtrans_blocks(c("nonsense").as_ptr()) }), "[]");
    }
}
