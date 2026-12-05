//! (从 hotkit 的 util/oneocr.rs 复制, 改了存放目录, 多取了每行的位置; 那边修了 bug 记得同步过来)
//! OneOCR — Windows 11 截图工具内置 OCR 引擎 (oneocr.dll) 的 Rust FFI 封装。
//!
//! 这是 `Windows.Media.Ocr` 的现代继任引擎 (深度学习模型), 中英混排、
//! 标点、字间距都原生正确, 不需要双引擎合并 / CJK 空格重组 / 数字标点
//! 归一化那套针对老引擎的后处理 —— `GetOcrLineContent` 直接给出干净文本。
//!
//! ## 授权与分发
//! oneocr.dll / oneocr.onemodel / onnxruntime.dll 是微软私有组件, **不随
//! ObTrans 分发**。运行时从系统已安装的截图工具包
//! (`WindowsApps\Microsoft.ScreenSketch_*\SnippingTool\`) 自动镜像到
//! `%APPDATA%\ObTrans\oneocr\` 再加载 (见 [`ensure_local_copy`] 的详细说明:
//! 直接对包内路径 LoadLibrary 会被 Windows 加载器拒绝, 纯读文件/拷贝不受
//! 影响, 真机验证过)。包目录名带版本号 (系统更新会变), 运行时枚举所有
//! `Microsoft.ScreenSketch_*` 前缀目录, 逐个探测哪个真的有三件套 (同名
//! 前缀下可能混着没有 OCR 引擎的资源/框架包, 不能只挑一个就假设它对)。
//! 找不到该包 / 拷贝失败 / 加载失败 → 本模块返回 None, 调用方回落到
//! WinRT `util::ocr` 引擎, 全程静默无需用户操作。
//!
//! 接口签名与 MODEL_KEY 来自社区逆向项目 AuroraWright/oneocr。全部导出
//! 是纯 C ABI (i64 handle + UTF-8 c_char_p), x64 上 `extern "system"` 即可。
//!
//! 线程: pipeline 创建会加载 ~58MB 模型, 昂贵, 进程内建一次缓存复用;
//! RunOcrPipeline 用 Mutex 串行化 (OCR 本就受 OCR_IN_FLIGHT 保证同时只跑
//! 一个, Mutex 只为内部可变与安全)。

use std::ffi::CStr;
use std::sync::{Mutex, OnceLock};

use obtrans_core::OcrLine;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW, SetDllDirectoryW};
use windows::core::{PCSTR, PCWSTR};

/// CreateOcrPipeline 的模型解密 key (逆向得来, 与模型文件绑定)。含 6 个
/// 连续双引号, 末尾补 NUL 供 c_char_p。
const MODEL_KEY: &[u8] = b"kj)TGtrK>f]b[Piow.gU+nC@s\"\"\"\"\"\"4\0";

/// OneOCR 支持的图像边长范围 (逆向项目实测)。越界时返回 None 回落。
const MIN_DIM: i32 = 50;
const MAX_DIM: i32 = 10000;

#[repr(C)]
struct ImageStructure {
    /// 固定 3 (BGRA)。
    kind: i32,
    width: i32,
    height: i32,
    reserved: i32,
    /// 每行字节数 = width * 4。
    step_size: i64,
    data_ptr: *const u8,
}

// 所有导出返回 i64, 0 = 成功。
type FnOptsOut = unsafe extern "system" fn(*mut i64) -> i64;
type FnSetDelayLoad = unsafe extern "system" fn(i64, u8) -> i64;
type FnCreatePipeline = unsafe extern "system" fn(*const u8, *const u8, i64, *mut i64) -> i64;
type FnSetMaxLines = unsafe extern "system" fn(i64, i64) -> i64;
type FnRun = unsafe extern "system" fn(i64, *const ImageStructure, i64, *mut i64) -> i64;
type FnGetCount = unsafe extern "system" fn(i64, *mut i64) -> i64;
type FnGetSub = unsafe extern "system" fn(i64, i64, *mut i64) -> i64;
type FnGetContent = unsafe extern "system" fn(i64, *mut *const u8) -> i64;
/// 行的四个角 (x1,y1 … x4,y4, 左上起顺时针), 图里的像素
type FnGetBox = unsafe extern "system" fn(i64, *mut *const [f32; 8]) -> i64;
type FnRelease = unsafe extern "system" fn(i64) -> i64;

struct Engine {
    pipeline: i64,
    process_options: i64,
    run: FnRun,
    get_line_count: FnGetCount,
    get_line: FnGetSub,
    get_line_content: FnGetContent,
    get_line_box: FnGetBox,
    release_result: FnRelease,
}
// 句柄是进程内一次性初始化后只读的 i64 + 函数指针; RunOcrPipeline 由外层
// Mutex 串行化, 跨线程安全。
unsafe impl Send for Engine {}

static ENGINE: OnceLock<Mutex<Option<Engine>>> = OnceLock::new();

/// 定位系统截图工具包里的 SnippingTool 目录 (含 oneocr 三件套)。
/// 包目录名形如 `Microsoft.ScreenSketch_<版本号>_x64__8wekyb3d8bbwe`,
/// 版本号随系统更新变化, 枚举 `WindowsApps` 找前缀匹配项。**同名前缀下
/// 可能同时存在多个包**(实测机器上还有一个 `_neutral_~_` 的资源/框架包,
/// 版本号字符串是 "2022..." 开头, 没有 SnippingTool/oneocr 三件套) ——
/// 早期版本按"字典序最大即最新版本"猜测挑选, 猜中了那个空包, 导致回落
/// WinRT (code review 后真机复现)。不再猜版本新旧, 挨个候选包实际探测
/// 文件是否存在, 谁有全套文件就用谁。
fn oneocr_dir() -> Option<std::path::PathBuf> {
    let windows_apps = std::path::Path::new(r"C:\Program Files\WindowsApps");
    let read = match std::fs::read_dir(windows_apps) {
        Ok(r) => r,
        Err(e) => {
            log::info!("oneocr: cannot enumerate WindowsApps ({e}), using WinRT engine");
            return None;
        }
    };
    for entry in read.flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with("Microsoft.ScreenSketch_") {
            continue;
        }
        let dir = entry.path().join("SnippingTool");
        let all_present = ["oneocr.dll", "oneocr.onemodel", "onnxruntime.dll"]
            .iter()
            .all(|f| dir.join(f).exists());
        if all_present {
            return Some(dir);
        }
    }
    log::info!("oneocr: no Microsoft.ScreenSketch package with oneocr files found, using WinRT engine");
    None
}

fn to_wide_nul(p: &std::path::Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

/// 识别一张 top-down BGRA 位图。返回:
/// - `Some(lines)` — OneOCR 成功 (一行文字 + 它在图里的外框; 没认出字是空的);
/// - `None` — 引擎不可用 (文件缺失/加载失败) 或识别调用失败, 调用方回落。
pub fn recognize_bgra(pixels: &[u8], w: i32, h: i32) -> Option<Vec<OcrLine>> {
    if !(MIN_DIM..=MAX_DIM).contains(&w) || !(MIN_DIM..=MAX_DIM).contains(&h) {
        return None;
    }
    let cell = ENGINE.get_or_init(|| Mutex::new(unsafe { build_engine() }));
    let guard = cell.lock().ok()?;
    let eng = guard.as_ref()?;

    let img = ImageStructure {
        kind: 3,
        width: w,
        height: h,
        reserved: 0,
        step_size: (w * 4) as i64,
        data_ptr: pixels.as_ptr(),
    };
    unsafe {
        let mut result: i64 = 0;
        if (eng.run)(eng.pipeline, &img, eng.process_options, &mut result) != 0 {
            return None;
        }
        let mut count: i64 = 0;
        if (eng.get_line_count)(result, &mut count) != 0 {
            (eng.release_result)(result);
            return None;
        }
        let mut out = Vec::new();
        for i in 0..count {
            let mut line: i64 = 0;
            if (eng.get_line)(result, i, &mut line) != 0 {
                continue;
            }
            let mut content: *const u8 = std::ptr::null();
            if (eng.get_line_content)(line, &mut content) == 0 && !content.is_null() {
                let text = CStr::from_ptr(content as *const i8).to_string_lossy().into_owned();
                // 四个角 (左上、右上、右下、左下) → 正的外框; 拿不到位置就按行号摆, 至少顺序对。
                // 引擎给的四边形常常歪一点点 (长行两头差好几个像素), 高度不能取最高减最低 (会虚高, 字号跟着算大):
                // 取左右两条边的平均, 竖直方向以四个角的中心为准
                let mut quad: *const [f32; 8] = std::ptr::null();
                let (x, y, w, h) = if (eng.get_line_box)(line, &mut quad) == 0 && !quad.is_null() {
                    let q = *quad;
                    let xs = [q[0], q[2], q[4], q[6]];
                    let x0 = xs.iter().copied().fold(f32::MAX, f32::min);
                    let h = ((q[7] - q[1]).abs() + (q[5] - q[3]).abs()) / 2.0;
                    (x0, (q[1] + q[3] + q[5] + q[7]) / 4.0 - h / 2.0, xs.iter().copied().fold(f32::MIN, f32::max) - x0, h)
                } else {
                    (0.0, i as f32 * 30.0, 1.0, 20.0)
                };
                out.push(OcrLine { text, x, y, w, h });
            }
        }
        (eng.release_result)(result);
        Some(out)
    }
}

/// 把 WindowsApps 包内的三件套镜像到 `%APPDATA%\ObTrans\oneocr\` (仅当
/// 目标缺失或文件大小与源不同才拷, 增量、自动跟随截图工具更新)。
///
/// **为什么不直接对包内路径 LoadLibrary**: 实测 `LoadLibraryW` 直接指向
/// `WindowsApps\...\oneocr.dll` 返回 `ACCESS_DENIED (0x80070005)`, 尽管
/// `icacls` 显示该路径链对 `BUILTIN\Users` 有读权限、且本函数下面的
/// `read_dir`/`exists()` 都能正常工作 —— 说明这不是 NTFS ACL 挡的, 是
/// Windows 加载器对 MSIX 打包文件的 LoadLibrary 单独加了一层校验, 只挡
/// "把它当模块加载", 不挡"当普通文件读"。拷到 ObTrans 自己的目录后就是
/// 普通文件, LoadLibrary 正常 (code review 后真机复现并定位)。
fn ensure_local_copy(live_dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let dst = crate::config::dir().join("oneocr");
    std::fs::create_dir_all(&dst).ok()?;
    for f in ["oneocr.dll", "oneocr.onemodel", "onnxruntime.dll"] {
        let src_path = live_dir.join(f);
        let dst_path = dst.join(f);
        let need_copy = match (std::fs::metadata(&src_path), std::fs::metadata(&dst_path)) {
            (Ok(s), Ok(d)) => s.len() != d.len(),
            _ => true,
        };
        if need_copy && let Err(e) = std::fs::copy(&src_path, &dst_path) {
            log::warn!("oneocr: copy {f} failed: {e}, using WinRT engine");
            return None;
        }
    }
    Some(dst)
}

/// 加载 DLL + 建 pipeline。任何一步失败返回 None (调用方回落 WinRT)。
unsafe fn build_engine() -> Option<Engine> {
    let live_dir = oneocr_dir()?;
    let dir = ensure_local_copy(&live_dir)?;
    let dll_path = dir.join("oneocr.dll");
    let model_path = dir.join("oneocr.onemodel");
    if !dll_path.exists() || !model_path.exists() {
        log::debug!("oneocr: files not present, using WinRT engine");
        return None;
    }

    unsafe {
        // 让 oneocr.dll 能找到同目录的 onnxruntime.dll。
        let dir_wide = to_wide_nul(&dir);
        let _ = SetDllDirectoryW(PCWSTR(dir_wide.as_ptr()));

        let dll_wide = to_wide_nul(&dll_path);
        let hmod = match LoadLibraryW(PCWSTR(dll_wide.as_ptr())) {
            Ok(h) => h,
            Err(e) => {
                log::warn!("oneocr: LoadLibraryW failed: {e}");
                let _ = SetDllDirectoryW(PCWSTR::null());
                return None;
            }
        };

        macro_rules! load_fn {
            ($name:literal, $ty:ty) => {{
                match GetProcAddress(hmod, PCSTR(concat!($name, "\0").as_ptr())) {
                    Some(f) => std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(f),
                    None => {
                        log::warn!("oneocr: missing export {}", $name);
                        let _ = SetDllDirectoryW(PCWSTR::null());
                        return None;
                    }
                }
            }};
        }

        let create_init_options: FnOptsOut = load_fn!("CreateOcrInitOptions", FnOptsOut);
        let set_delay_load: FnSetDelayLoad =
            load_fn!("OcrInitOptionsSetUseModelDelayLoad", FnSetDelayLoad);
        let create_pipeline: FnCreatePipeline = load_fn!("CreateOcrPipeline", FnCreatePipeline);
        let create_process_options: FnOptsOut = load_fn!("CreateOcrProcessOptions", FnOptsOut);
        let set_max_lines: FnSetMaxLines =
            load_fn!("OcrProcessOptionsSetMaxRecognitionLineCount", FnSetMaxLines);
        let run: FnRun = load_fn!("RunOcrPipeline", FnRun);
        let get_line_count: FnGetCount = load_fn!("GetOcrLineCount", FnGetCount);
        let get_line: FnGetSub = load_fn!("GetOcrLine", FnGetSub);
        let get_line_content: FnGetContent = load_fn!("GetOcrLineContent", FnGetContent);
        let get_line_box: FnGetBox = load_fn!("GetOcrLineBoundingBox", FnGetBox);
        let release_result: FnRelease = load_fn!("ReleaseOcrResult", FnRelease);

        let ok = |code: i64, what: &str| -> bool {
            if code != 0 {
                log::warn!("oneocr: {what} failed (code {code})");
                false
            } else {
                true
            }
        };

        let mut init_options: i64 = 0;
        if !ok(create_init_options(&mut init_options), "CreateOcrInitOptions")
            || !ok(set_delay_load(init_options, 0), "SetUseModelDelayLoad")
        {
            let _ = SetDllDirectoryW(PCWSTR::null());
            return None;
        }

        let mut model_bytes: Vec<u8> = model_path.to_string_lossy().into_owned().into_bytes();
        model_bytes.push(0);
        let mut pipeline: i64 = 0;
        if !ok(
            create_pipeline(
                model_bytes.as_ptr(),
                MODEL_KEY.as_ptr(),
                init_options,
                &mut pipeline,
            ),
            "CreateOcrPipeline",
        ) {
            let _ = SetDllDirectoryW(PCWSTR::null());
            return None;
        }

        let mut process_options: i64 = 0;
        if !ok(create_process_options(&mut process_options), "CreateOcrProcessOptions")
            || !ok(set_max_lines(process_options, 1000), "SetMaxRecognitionLineCount")
        {
            let _ = SetDllDirectoryW(PCWSTR::null());
            return None;
        }

        // 恢复默认 DLL 搜索路径 (onnxruntime.dll 已随 oneocr.dll 静态导入解析)。
        let _ = SetDllDirectoryW(PCWSTR::null());
        let _ = hmod; // 进程生命周期内不卸载
        let _keep: HMODULE = hmod;

        log::info!("oneocr: engine ready");
        Some(Engine {
            pipeline,
            process_options,
            run,
            get_line_count,
            get_line,
            get_line_content,
            get_line_box,
            release_result,
        })
    }
}
