// obtrans-core 的 C 接口 (实现在 core/src/ffi.rs, 改那边记得同步这里)。
// 进出都是 UTF-8 的 C 字符串, 结构化数据走 JSON。返回的字符串用 obtrans_free 还回去。
#ifndef OBTRANS_H
#define OBTRANS_H

#include <stdint.h>

// 原文的语言: "zh" 或 "en"
char *obtrans_detect(const char *text);

// engine_json = {"kind": "google" | "openai" | "anthropic", "base_url", "key", "model"}, from = "zh" | "en"
// 返回 [{"url", "headers": [[名, 值], ...], "body", "timeout": 最多等几秒}, ...], 全是 POST, 按顺序发; engine_json 不对返回 []
char *obtrans_requests(const char *engine_json, const char *text, const char *from);

// 解析一个响应: {"text", "dict"}, 出错是 {"error": "给用户看的原因"}
char *obtrans_parse(const char *kind, int32_t status, const char *body);

// 屏幕翻译的请求 (一行进一行出, 一律译成中文), 返回同 obtrans_requests
char *obtrans_line_requests(const char *engine_json, const char *text);

// OCR 的行按位置归成段: lines_json = [{"text", "x", "y", "w", "h"}, ...] (像素, 左上角原点)
// 返回 [{"text", "x", "y", "w", "h", "line_h", "lines"}, ...]; lines_json 不对返回 []
char *obtrans_blocks(const char *lines_json);

// OCR 的多行结果合并成段落
char *obtrans_merge_lines(const char *text);

// 原文是一个英文单词时, 查音标的请求 {"url", "headers", "body", "timeout"} (POST); 不是单词返回空串
char *obtrans_phonetic_request(const char *text);

// 音标请求的响应 → "英 /…/   美 /…/"; 查不到返回空串
char *obtrans_parse_phonetic(int32_t status, const char *body);

void obtrans_free(char *s);

#endif
