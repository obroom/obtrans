//! 用 WinHTTP 发请求 (系统自带, 不带 HTTP / TLS 库)。
//! `WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY` = 跟随系统代理设置 —— Google 翻译在国内全靠它。

use std::ffi::c_void;
use std::time::{Duration, Instant};

use obtrans_core::HttpReq;
use obui::win::wide;
use windows::Win32::Foundation::GetLastError;
use windows::Win32::Networking::WinHttp::*;
use windows::core::{PCWSTR, w};

/// 关句柄的守卫: 哪条路退出都不漏
struct Handle(*mut c_void);
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

/// POST 出去, 返回 (状态码, 响应正文)。Err = 给用户看的原因 (连不上、超时)。阻塞, 放后台线程调。
///
/// 总时间在这里掐表 (`req.timeout`): WinHTTP 的超时是一步一步分开算的, 有的服务一边想一边发空行, 永远不超时。
/// 到点就不等了, 那个线程收完或者自己超时之后退出, 结果没人要
pub fn post(req: &HttpReq) -> Result<(u16, String), String> {
    let (start, limit) = (Instant::now(), Duration::from_secs(req.timeout));
    let (tx, rx) = std::sync::mpsc::channel();
    let r = req.clone();
    std::thread::spawn(move || tx.send(send(w!("POST"), &r)));
    match rx.recv_timeout(limit) {
        // 比一下时间: WinHTTP 的连接超时也是 10 秒, 跟「测试」的同时到, 统一报下面这句
        Ok(result) if start.elapsed() < limit => result,
        _ => Err(format!("超过 {} 秒没有结果, 这个模型 (引擎) 的连接速度不行, 换一个试试, 或检查网络和代理", req.timeout)),
    }
}

/// GET (检查更新用)
pub fn get(url: &str) -> Result<(u16, String), String> {
    // timeout 只有 post 看, 这里只受 WinHTTP 自己的超时管
    send(w!("GET"), &HttpReq { url: url.to_string(), headers: Vec::new(), body: String::new(), timeout: 0 })
}

fn send(method: PCWSTR, req: &HttpReq) -> Result<(u16, String), String> {
    let (secure, rest) = match req.url.split_once("://") {
        Some(("https", r)) => (true, r),
        Some(("http", r)) => (false, r),
        _ => return Err(format!("接口地址要以 https:// 或 http:// 开头: {}", req.url)),
    };
    let (authority, path) = rest.split_once('/').map_or((rest, String::from("/")), |(a, p)| (a, format!("/{p}")));
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if p.parse::<u16>().is_ok() => (h, p.parse::<u16>().unwrap()),
        _ => (authority, if secure { 443 } else { 80 }),
    };
    let headers: String = req.headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
    let (whost, wpath, wheaders) = (wide(host), wide(&path), headers.encode_utf16().collect::<Vec<u16>>());
    let body = req.body.as_bytes();
    unsafe {
        // 整个进程共用一个会话 (句柄可以跨线程用): 连接留着复用, 第二次起不用再握手 —— 实测 3 秒 → 0.3 秒
        static SESSION: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let session = *SESSION.get_or_init(|| {
            let s = WinHttpOpen(w!("ObTrans"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, None, None, 0);
            // 解析 / 连接 10 秒, 发送 30 秒; 接收 2 分钟 (总时间由 post 掐, 见 HttpReq::timeout)
            let _ = WinHttpSetTimeouts(s, 10_000, 10_000, 30_000, 120_000);
            s as usize
        }) as *mut c_void;
        if session.is_null() {
            return Err(net_error());
        }
        let conn = Handle(WinHttpConnect(session, PCWSTR(whost.as_ptr()), port, 0));
        if conn.0.is_null() {
            return Err(net_error());
        }
        let flags = if secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let request = Handle(WinHttpOpenRequest(conn.0, method, PCWSTR(wpath.as_ptr()), None, None, std::ptr::null(), flags));
        if request.0.is_null() {
            return Err(net_error());
        }
        // 空的就传 None: 空切片的指针是悬空的, WinHTTP 照样会去读 (实测直接崩)
        let (h, b) = ((!wheaders.is_empty()).then_some(&wheaders[..]), (!body.is_empty()).then_some(body.as_ptr() as *const c_void));
        if WinHttpSendRequest(request.0, h, b, body.len() as u32, body.len() as u32, 0).is_err() || WinHttpReceiveResponse(request.0, std::ptr::null_mut()).is_err() {
            return Err(net_error());
        }
        let (mut status, mut size) = (0u32, 4u32);
        let _ = WinHttpQueryHeaders(request.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, None, Some(&mut status as *mut u32 as *mut c_void), &mut size, std::ptr::null_mut());
        let mut out = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            let mut n = 0u32;
            if WinHttpReadData(request.0, buf.as_mut_ptr() as *mut c_void, buf.len() as u32, &mut n).is_err() {
                return Err(net_error());
            }
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n as usize]);
        }
        Ok((status as u16, String::from_utf8_lossy(&out).into_owned()))
    }
}

/// 刚失败的那次调用的原因, 说成人话
fn net_error() -> String {
    let code = unsafe { GetLastError() }.0;
    let what = match code {
        12002 => "连接超时",
        12007 => "找不到服务器 (域名解析失败)",
        12029..=12031 => "连不上服务器",
        12175 => "安全连接 (TLS) 失败",
        _ => "网络请求失败",
    };
    format!("{what}, 请检查网络或代理 (错误 {code})")
}

#[cfg(test)]
mod tests {
    use obtrans_core::{Engine, Kind, Lang, join, parse, requests};

    /// 真的联网翻译一次 (要能连上 Google): `cargo test -p obtrans live -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_google() {
        let run = |text: &str, from: Lang| {
            let parts: Vec<_> = requests(&Engine::google(), text, from).iter().map(|r| super::post(r).and_then(|(s, b)| parse(Kind::Google, s, &b)).unwrap()).collect();
            (parts.len(), join(parts))
        };
        let (_, word) = run("hello", Lang::En);
        println!("{word:?}");
        assert!(word.text.contains("你好") && !word.dict.is_empty());
        assert!(run("苹果", Lang::Zh).1.text.to_lowercase().contains("apple"));
        // 长文: 切成几块, 每块都翻出来了
        let long = "Rust is a systems programming language focused on safety and speed.\n".repeat(150);
        let (n, t) = run(&long, Lang::En);
        println!("{n} chunks, {} chars out", t.text.chars().count());
        assert!(n >= 3 && t.text.matches("Rust").count() >= 140);
    }

    #[test]
    fn rejects_bad_urls_and_reports_dead_hosts() {
        let req = |url: &str| obtrans_core::HttpReq { url: url.into(), headers: vec![], body: String::new(), timeout: 10 };
        assert!(super::post(&req("ftp://x/y")).unwrap_err().contains("https://"));
        // 本机没人听的端口: 连不上, 报成人话而不是崩
        assert!(super::post(&req("http://127.0.0.1:9/x")).unwrap_err().contains("错误"));
    }

    #[test]
    fn gives_up_on_a_silent_server() {
        // 连得上但一直不回话
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let req = obtrans_core::HttpReq { url: format!("http://{}/x", l.local_addr().unwrap()), headers: vec![], body: String::new(), timeout: 1 };
        let start = std::time::Instant::now();
        assert!(super::post(&req).unwrap_err().contains("超过 1 秒"));
        assert!(start.elapsed().as_secs() < 5);
    }
}
