// obtrans-core 的 C 接口 (实现在 core/src/ffi.rs, 改那边记得同步这里)。
// 进出都是 UTF-8 的 C 字符串, 结构化数据走 JSON。返回的字符串用 obtrans_free 还回去。
#ifndef OBTRANS_H
#define OBTRANS_H

#include <stdint.h>

// 原文的语言: "zh" 或 "en"
char *obtrans_detect(const char *text);

// engine_json = {"kind": "google" | "openai" | "anthropic", "base_url", "key", "model"}, from = "zh" | "en"
// 返回 [{"url", "headers": [[名, 值], ...], "body"}, ...], 全是 POST, 按顺序发; engine_json 不对返回 []
char *obtrans_requests(const char *engine_json, const char *text, const char *from);

// 解析一个响应: {"text", "dict"}, 出错是 {"error": "给用户看的原因"}
char *obtrans_parse(const char *kind, int32_t status, const char *body);

// OCR 的多行结果合并成段落
char *obtrans_merge_lines(const char *text);

void obtrans_free(char *s);

#endif
