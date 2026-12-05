//! (从 hotkit 的 util/ocr.rs 原样复制; 那边修了 bug 记得同步过来)
//! WinRT `Windows.Media.Ocr` 封装 — BGRA 裸像素进, 重组好的文本出。
//!
//! 引擎与语言模型都是 OS 自带组件, 完全离线, 不带任何模型进包。
//! 必须在已 `CoInitializeEx` 的后台线程调用 (`RecognizeAsync(..).get()` 阻塞
//! 几十~几百 ms, 绝不能放主线程 — LL hook 300ms 超时红线)。
//!
//! ## 双引擎按行合并
//! 系统引擎一次只能用一种语言, 中文引擎读英文会出 "lJsage:"(Usage:)、
//! "G卮5引"(Global/ON) 这类灾难, 反之亦然。策略: 主引擎(用户 profile
//! 语言)之外, 若系统还装了互补文种的 OCR 语言包(中日韩主 → 找英文;
//! 拉丁主 → 找中文), 同一张图跑两遍, 按行的包围盒几何对齐后逐行择优:
//! 有连续 CJK 的行信 CJK 引擎, 纯拉丁行信拉丁引擎。没装互补语言包时
//! 自动退回单引擎, 行为同旧版。

use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::{OcrEngine, OcrResult};
use windows::Storage::Streams::DataWriter;

/// OcrEngine 的图像尺寸上限 (MaxImageDimension, Win10/11 实测 2600)。
/// 硬编码避免主线程为读一个常量去碰 WinRT 激活工厂; 抠图阶段超限先缩放。
pub const MAX_IMAGE_DIMENSION: i32 = 2600;

/// 相邻两词的水平间距超过词高的这个比例 → 判定原文有真空格。
/// 依据: 常见 UI 字体空格宽 ~0.25-0.5em, 相邻字的字距 <0.1em;
/// 词包围盒高度 ≈ 0.7-1.0em (CJK 满高, 拉丁 x-height 偏矮), 0.25 落在
/// 两者之间且对两类字都安全。
const SPACE_GAP_RATIO: f32 = 0.25;

pub enum OcrError {
    /// 系统没有任何可用 OCR 语言包 (N/KN 版 Windows 或语言包全卸载)
    NoLanguage,
    /// WinRT 调用失败 (细节进日志)
    Failed(windows::core::Error),
}

/// 双引擎行匹配: 纵向重叠超过较矮行高的这个比例才算同一视觉行。
/// 失配的后果是可预测的: 拉丁行走"未匹配行按纵坐标插回"路径, 同一行
/// 文字可能以两个引擎的版本各出现一次 (重复优于丢失)。
const LINE_OVERLAP_RATIO: f32 = 0.5;

/// 一行识别结果: 重组好的文本 + 行包围盒 (词包围盒的并集)。
struct LineData {
    text: String,
    top: f32,
    bottom: f32,
    left: f32,
    right: f32,
}

/// 识别一张 top-down BGRA 位图 (w*h*4 字节, GetDIBits biHeight 取负的输出)。
/// 调用方保证 w/h ≤ [`MAX_IMAGE_DIMENSION`]。
pub fn recognize_bgra(pixels: &[u8], w: i32, h: i32) -> Result<String, OcrError> {
    let (primary, secondary, primary_is_cjk) = create_engines()?;

    // Vec<u8> → IBuffer: DataWriter 是最直路径 (不引 Cryptography 命名空间)
    let writer = DataWriter::new().map_err(OcrError::Failed)?;
    writer.WriteBytes(pixels).map_err(OcrError::Failed)?;
    let buffer = writer.DetachBuffer().map_err(OcrError::Failed)?;

    // GetDIBits 出来的 A 字节是 0 — 用 Ignore 明确告诉引擎别当成全透明
    // (抠图阶段还把 A 置了 0xFF, 双保险)。
    let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
        &buffer,
        BitmapPixelFormat::Bgra8,
        w,
        h,
        BitmapAlphaMode::Ignore,
    )
    .map_err(OcrError::Failed)?;

    // 两个引擎的识别先全部发起、再依次取结果 — IAsyncOperation 在线程池
    // 并行执行, 墙钟时间从两者之和降为两者较大值 (code review)。
    // ⚠️ OcrEngine 必须活到 .get() 返回: 发起 async 后立刻 drop 引擎会把
    // 在飞的识别一起取消, .get() 恒失败被 .ok() 静默吞掉 → 每次都退回
    // 单引擎, 英文全变中文引擎乱码 (v0.1.931 真机踩过, 勿再按值消费)。
    let primary_op = primary.RecognizeAsync(&bitmap).map_err(OcrError::Failed)?;
    let secondary_op = secondary
        .as_ref()
        .and_then(|engine| engine.RecognizeAsync(&bitmap).ok());

    let primary_lines = {
        let result: OcrResult = primary_op.join().map_err(OcrError::Failed)?;
        extract_lines(&result)
    };
    // 副引擎失败不致命 — 静默退回单引擎结果。
    let secondary_lines: Option<Vec<LineData>> =
        secondary_op.and_then(|op| op.join().ok()).map(|r| extract_lines(&r));
    drop(secondary);
    log::debug!(
        "ocr merge: primary {} lines, secondary {} lines",
        primary_lines.len(),
        secondary_lines.as_ref().map_or(0, |v| v.len())
    );

    let text = match secondary_lines {
        Some(sec) if !sec.is_empty() => {
            let (cjk, latin) = if primary_is_cjk {
                (primary_lines, sec)
            } else {
                (sec, primary_lines)
            };
            merge_lines(cjk, latin)
        }
        _ => primary_lines
            .into_iter()
            .map(|l| l.text)
            .collect::<Vec<_>>()
            .join("\r\n"),
    };
    Ok(text)
}

/// 语言策略:
/// 1. 主引擎: 用户 profile 语言 → 空则退到系统已装 OCR 语言列表第一项
///    → 都没有 → NoLanguage → 调用方 toast 提示装语言包;
/// 2. 副引擎(尽力而为): 主引擎是中日韩 → 在已装列表里找第一个 en*;
///    主引擎是拉丁 → 找第一个 zh*。找不到就单引擎。
fn create_engines() -> Result<(OcrEngine, Option<OcrEngine>, bool), OcrError> {
    let primary = match OcrEngine::TryCreateFromUserProfileLanguages() {
        Ok(e) => e,
        // WinRT 返回 null 时 windows crate 映射为 Err, 自然落到 fallback
        Err(_) => {
            let langs =
                OcrEngine::AvailableRecognizerLanguages().map_err(|_| OcrError::NoLanguage)?;
            let lang = langs.GetAt(0).map_err(|_| OcrError::NoLanguage)?;
            OcrEngine::TryCreateFromLanguage(&lang).map_err(|_| OcrError::NoLanguage)?
        }
    };

    let primary_tag = primary
        .RecognizerLanguage()
        .and_then(|l| l.LanguageTag())
        .map(|t| t.to_string())
        .unwrap_or_default();
    let primary_is_cjk = ["zh", "ja", "ko"].iter().any(|p| primary_tag.starts_with(p));
    let want = if primary_is_cjk { "en" } else { "zh" };

    let mut secondary = None;
    if let Ok(langs) = OcrEngine::AvailableRecognizerLanguages() {
        let n = langs.Size().unwrap_or(0);
        for i in 0..n {
            let Ok(lang) = langs.GetAt(i) else { continue };
            let Ok(tag) = lang.LanguageTag() else { continue };
            if tag.to_string().starts_with(want) {
                secondary = OcrEngine::TryCreateFromLanguage(&lang).ok();
                break;
            }
        }
    }
    log::debug!(
        "ocr engines: primary={primary_tag} secondary={}",
        if secondary.is_some() { want } else { "none" }
    );
    Ok((primary, secondary, primary_is_cjk))
}

/// 按 Lines→Words 逐行重组, 绕开 `OcrResult.Text()` 的 CJK 空格病 —
/// 中文每个字是一个 Word, 直接用 Text() 会拼成 "你 好 世 界"。
///
/// 补空格用**几何判断**: 相邻两词的 BoundingRect 水平间距超过词高的
/// [`SPACE_GAP_RATIO`] 才是原文里的真空格 (纯字符类规则会把 "七月 16"
/// 的真空格也吞掉, 已踩过)。rect 拿不到时退回字符类规则: 两侧都不是
/// CJK 才补空格。
fn extract_lines(result: &OcrResult) -> Vec<LineData> {
    let mut out = Vec::new();
    let Ok(lines) = result.Lines() else {
        return out;
    };
    let n = lines.Size().unwrap_or(0);
    for i in 0..n {
        let Ok(line) = lines.GetAt(i) else { continue };
        let Ok(words) = line.Words() else { continue };
        let m = words.Size().unwrap_or(0);
        let mut text = String::new();
        // 行包围盒 = 词包围盒的并集
        let (mut top, mut bottom, mut left, mut right) =
            (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        // 上一个词的 (右缘 X, 高度), 供几何空格判断。
        let mut prev_box: Option<(f32, f32)> = None;
        for j in 0..m {
            let Ok(word) = words.GetAt(j) else { continue };
            let Ok(t) = word.Text() else { continue };
            let t = t.to_string();
            if t.is_empty() {
                continue;
            }
            let rect = word.BoundingRect().ok();
            if !text.is_empty() {
                let need_space = match (prev_box, rect) {
                    (Some((prev_right, prev_h)), Some(r)) => {
                        let gap = r.X - prev_right;
                        gap > prev_h.max(r.Height) * SPACE_GAP_RATIO
                    }
                    // fallback: 两侧都不是 CJK 才补空格
                    _ => match (text.chars().last(), t.chars().next()) {
                        (Some(prev), Some(next)) => !is_cjk(prev) && !is_cjk(next),
                        _ => false,
                    },
                };
                if need_space {
                    text.push(' ');
                }
            }
            if let Some(r) = rect {
                prev_box = Some((r.X + r.Width, r.Height));
                top = top.min(r.Y);
                bottom = bottom.max(r.Y + r.Height);
                left = left.min(r.X);
                right = right.max(r.X + r.Width);
            }
            text.push_str(&t);
        }
        if text.is_empty() {
            continue;
        }
        // rect 全拿不到时给退化值 (行序号当纵坐标, 保持相对顺序)。
        if top == f32::MAX {
            top = i as f32;
            bottom = top + 1.0;
            left = 0.0;
            right = 1.0;
        }
        out.push(LineData {
            text: normalize_digit_punct(&text),
            top,
            bottom,
            left,
            right,
        });
    }
    out
}

/// 双引擎逐行择优合并。
///
/// 以 CJK 引擎的行为骨架。行匹配 = 纵向重叠超过较矮行高的
/// [`LINE_OVERLAP_RATIO`] **且横向区间相交**(不查横向会把两栏布局中
/// 同排不同栏的行错配, 右栏内容被整行吞掉, code review); 每条拉丁行
/// 只归属重叠最大的一条骨架行(多归属会让同段文字重复输出)。匹配到的
/// 拉丁行按 X 排序空格拼接后逐行决策:
/// - 有 ≥2 连续 CJK 字 → 真中文, 信 CJK 引擎;
/// - 一个 CJK 字都没有 → 纯拉丁行, 信拉丁引擎 ("lJsage:" → "Usage:");
/// - 只有孤立 CJK 字(中文引擎读英文的典型垃圾 "G卮5引") → 比较两边
///   字母数字量, 拉丁侧信息量更大才换 (防误杀 "A股" 这类真实短混排)。
///
/// 未匹配的拉丁行 (CJK 引擎整行漏掉的) 按纵坐标插回。
fn merge_lines(cjk: Vec<LineData>, latin: Vec<LineData>) -> String {
    // 每条拉丁行 → 唯一归属的骨架行索引 (取纵向重叠最大者)
    let mut assigned: Vec<Option<usize>> = Vec::with_capacity(latin.len());
    for ll in &latin {
        let mut best: Option<(usize, f32)> = None;
        for (j, l) in cjk.iter().enumerate() {
            let overlap = l.bottom.min(ll.bottom) - l.top.max(ll.top);
            let min_h = (l.bottom - l.top).min(ll.bottom - ll.top);
            let h_intersect = l.right.min(ll.right) - l.left.max(ll.left);
            if overlap > min_h * LINE_OVERLAP_RATIO
                && h_intersect > 0.0
                && best.is_none_or(|(_, bo)| overlap > bo)
            {
                best = Some((j, overlap));
            }
        }
        assigned.push(best.map(|(j, _)| j));
    }

    // (top, left, text)
    let mut entries: Vec<(f32, f32, String)> = Vec::new();
    for (j, l) in cjk.iter().enumerate() {
        let mut matched: Vec<&LineData> = latin
            .iter()
            .enumerate()
            .filter(|(i, _)| assigned[*i] == Some(j))
            .map(|(_, ll)| ll)
            .collect();
        matched.sort_by(|a, b| a.left.partial_cmp(&b.left).unwrap_or(std::cmp::Ordering::Equal));
        let latin_text = matched
            .iter()
            .map(|m| m.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");

        let chosen = decide_line(&l.text, &latin_text);
        entries.push((l.top, l.left, chosen));
    }

    // CJK 引擎整行漏掉、只有拉丁引擎认出来的行
    for (i, ll) in latin.iter().enumerate() {
        if assigned[i].is_none() && !ll.text.trim().is_empty() {
            entries.push((ll.top, ll.left, ll.text.clone()));
        }
    }

    entries.sort_by(|a, b| {
        a.0.partial_cmp(&b.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
    });
    entries
        .into_iter()
        .map(|e| e.2)
        .collect::<Vec<_>>()
        .join("\r\n")
}

/// 单行择优, 规则见 [`merge_lines`] 文档。
fn decide_line(cjk_text: &str, latin_text: &str) -> String {
    if latin_text.trim().is_empty() {
        return cjk_text.to_string();
    }
    if longest_cjk_letter_run(cjk_text) >= 2 {
        return cjk_text.to_string();
    }
    let cjk_letters = cjk_text.chars().filter(|&c| is_cjk_letter(c)).count();
    if cjk_letters == 0 {
        // 纯拉丁行 (全角标点不算 CJK 字) — 拉丁引擎准得多
        return latin_text.to_string();
    }
    // 孤立 CJK 字: 大概率是中文引擎读英文的垃圾, 但也可能是 "A股" 这类
    // 真实短混排 — 只在拉丁侧信息量严格更大时才换。
    let cjk_score = cjk_text
        .chars()
        .filter(|&c| c.is_ascii_alphanumeric() || is_cjk_letter(c))
        .count();
    let latin_score = latin_text.chars().filter(char::is_ascii_alphanumeric).count();
    if latin_score > cjk_score {
        latin_text.to_string()
    } else {
        cjk_text.to_string()
    }
}

/// 最长连续 CJK 文字 (不含标点) 游程。
fn longest_cjk_letter_run(s: &str) -> usize {
    let mut best = 0;
    let mut cur = 0;
    for c in s.chars() {
        if is_cjk_letter(c) {
            cur += 1;
            best = best.max(cur);
        } else {
            cur = 0;
        }
    }
    best
}

/// 数字语境的标点归一化 — 引擎在中文语境里偏向输出全角标点, 还会把
/// 范围横杠误识别为汉字"一"(字形几乎一样)。只在**严格的数字语境**下
/// 替换, 正常中文文本 ("时间：3点"、"三分之一") 原样保留:
/// - 全角冒号/句点夹在 ASCII 数字之间 → 半角  ("2：00" → "2:00")
/// - 数字后的全角逗号: 后面也是数字 → 半角千分位 ("1，234" → "1,234");
///   后面是拉丁字母/空格/时间词 → 半角+空格 ("16，上午" → "16, 上午");
///   后面是其他中文 → **原样保留** ("共花了300，还挺值" 不动, 否则就是
///   我们主动篡改正常中文标点, code review)
/// - "一"/全角横杠前面是数字、后面是数字或"上午/下午" → "-"
///   ("2:00一上午3:00" → "2:00-上午3:00")
fn normalize_digit_punct(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    for i in 0..chars.len() {
        let c = chars[i];
        let prev = if i > 0 { Some(chars[i - 1]) } else { None };
        let next = chars.get(i + 1).copied();
        let next2 = chars.get(i + 2).copied();
        let prev_digit = prev.is_some_and(|p| p.is_ascii_digit());
        let next_digit = next.is_some_and(|n| n.is_ascii_digit());
        // "上午"/"下午" 开头 → 时间范围语境
        let next_ampm = matches!(next, Some('上') | Some('下')) && next2 == Some('午');
        match c {
            '：' | '．' if prev_digit && next_digit => {
                out.push(if c == '：' { ':' } else { '.' });
            }
            '，' if prev_digit && next_digit => {
                out.push(','); // 千分位, 不加空格
            }
            '，' if prev_digit
                && (next_ampm
                    || matches!(next, Some(' '))
                    || next.is_some_and(|n| n.is_ascii_alphabetic())) =>
            {
                out.push(',');
                if next != Some(' ') {
                    out.push(' ');
                }
            }
            '一' | '－' | '—' if prev_digit && (next_digit || next_ampm) => {
                out.push('-');
            }
            _ => out.push(c),
        }
    }
    out
}

/// 宽口径 CJK 判定 (= 窄口径文字 + CJK 标点/全角符号) — 只用于空格
/// 拼接的 fallback。区段列表只在 is_cjk_letter 存在一份, 这里叠加标点。
fn is_cjk(c: char) -> bool {
    is_cjk_letter(c)
        || matches!(c as u32,
            0x2E80..=0x303F      // CJK 部首/符号/标点 (含 。、《》)
            | 0xFF00..=0xFFEF    // 全角标点/字母 (，！？：)
        )
}

/// 窄口径 CJK **文字**判定 (不含标点/全角符号) — 用于行择优:
/// "3％ 10.79 》" 这类只有全角标点的行不能算中文行。
fn is_cjk_letter(c: char) -> bool {
    matches!(c as u32,
        0x3040..=0x30FF      // 平/片假名
        | 0x3400..=0x4DBF    // 扩展 A
        | 0x4E00..=0x9FFF    // 基本区
        | 0xF900..=0xFAFF    // 兼容表意
        | 0x20000..=0x2FA1F  // 扩展 B+
    )
}
