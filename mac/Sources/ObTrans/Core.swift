// 翻译逻辑的 Swift 这一头: 调 Rust 的 obtrans-core 拼请求 / 解析响应, 请求用 URLSession 发 (自动跟随系统代理)。
// 另外是配置: 普通项放 UserDefaults, API Key 放钥匙串。

import CObTrans
import Foundation
import Security

enum Lang: String {
    case zh, en
    var other: Lang { self == .zh ? .en : .zh }
    /// 方向按钮上的字 (self = 原文的语言)
    var label: String { self == .zh ? "中 → 英" : "英 → 中" }
}

struct Translation {
    var text: String
    /// 词典释义 (只有 Google 查单词时有)
    var dict: String
}

/// 给用户看的出错原因
struct TransError: Error {
    let message: String
}

/// 一个引擎。字段名跟 Rust 那边的 JSON 对着, 不要改
struct Engine: Codable {
    var kind: String // "google" | "openai" | "anthropic"
    var base_url: String = ""
    var key: String = ""
    var model: String = ""
}

enum Core {
    /// 取走 Rust 返回的字符串并还回去
    private static func take(_ p: UnsafeMutablePointer<CChar>?) -> String {
        guard let p else { return "" }
        defer { obtrans_free(p) }
        return String(cString: p)
    }

    static func detect(_ text: String) -> Lang {
        Lang(rawValue: take(obtrans_detect(text))) ?? .en
    }

    static func mergeLines(_ text: String) -> String {
        take(obtrans_merge_lines(text))
    }

    private struct Req: Decodable {
        let url: String
        let headers: [[String]]
        let body: String
    }

    /// 原文是一个英文单词时查英美音标 (有道词典的接口, 跟用哪个翻译引擎无关); 别的情况或查不到是 nil
    private static func phonetic(_ text: String, from: Lang) async -> String? {
        guard from == .en else { return nil }
        let json = take(obtrans_phonetic_request(text))
        guard !json.isEmpty, let req = try? JSONDecoder().decode(Req.self, from: Data(json.utf8)), let url = URL(string: req.url) else { return nil }
        var r = URLRequest(url: url)
        r.httpMethod = "POST"
        r.httpBody = Data(req.body.utf8)
        r.timeoutInterval = 10
        for h in req.headers where h.count == 2 { r.setValue(h[1], forHTTPHeaderField: h[0]) }
        guard let (data, response) = try? await URLSession.shared.data(for: r) else { return nil }
        let s = take(obtrans_parse_phonetic(Int32((response as? HTTPURLResponse)?.statusCode ?? 0), String(decoding: data, as: UTF8.self)))
        return s.isEmpty ? nil : s
    }

    /// 翻译一段文字: 长文会被切成几块, 一块一个请求, 按顺序发, 最后接起来。
    /// 英文单词顺便查音标 (跟翻译同时发), 查到就排在词典释义前面
    static func translate(_ engine: Engine, _ text: String, from: Lang) async -> Result<Translation, TransError> {
        async let ph = phonetic(text, from: from)
        switch await translateOnly(engine, text, from: from) {
        case .success(var t):
            if let p = await ph { t.dict = t.dict.isEmpty ? p : p + "\n" + t.dict }
            return .success(t)
        case .failure(let e):
            return .failure(e)
        }
    }

    private static func translateOnly(_ engine: Engine, _ text: String, from: Lang) async -> Result<Translation, TransError> {
        guard let engineJSON = try? JSONEncoder().encode(engine),
              let reqs = try? JSONDecoder().decode([Req].self, from: Data(take(obtrans_requests(String(decoding: engineJSON, as: UTF8.self), text, from.rawValue)).utf8)),
              !reqs.isEmpty
        else { return .failure(TransError(message: "引擎配置不对")) }

        var parts: [Translation] = []
        for req in reqs {
            guard let url = URL(string: req.url) else { return .failure(TransError(message: "接口地址不对: \(req.url)")) }
            var r = URLRequest(url: url)
            r.httpMethod = "POST"
            r.httpBody = Data(req.body.utf8)
            r.timeoutInterval = 120 // AI 翻长文要想一会儿
            for h in req.headers where h.count == 2 { r.setValue(h[1], forHTTPHeaderField: h[0]) }
            let data: Data, response: URLResponse
            do {
                (data, response) = try await URLSession.shared.data(for: r)
            } catch {
                return .failure(TransError(message: "网络请求失败, 请检查网络或代理 (\(error.localizedDescription))"))
            }
            let status = Int32((response as? HTTPURLResponse)?.statusCode ?? 0)
            let parsed = take(obtrans_parse(engine.kind, status, String(decoding: data, as: UTF8.self)))
            guard let obj = try? JSONSerialization.jsonObject(with: Data(parsed.utf8)) as? [String: String] else {
                return .failure(TransError(message: "解析响应失败"))
            }
            if let e = obj["error"] { return .failure(TransError(message: e)) }
            parts.append(Translation(text: obj["text"] ?? "", dict: obj["dict"] ?? ""))
        }
        // 只有一块时才带词典释义 (跟 Rust 的 join 一样)
        if parts.count == 1 { return .success(parts[0]) }
        return .success(Translation(text: parts.map(\.text).joined(separator: "\n"), dict: ""))
    }
}

// ───────────── 配置 ─────────────

/// 一个 AI 服务。不分厂家, 只分接口格式: DeepSeek / OpenAI / 本机的模型都是 OpenAI 兼容, Claude 是 Anthropic。
/// Key 不在这里, 在钥匙串里 (按 id 存)
struct Service: Codable, Identifiable, Equatable {
    var id: String
    var name: String
    var kind: String // "openai" | "anthropic"
    var base_url: String
    var model: String
}

enum Config {
    /// 「添加服务」的预设: (名称, 接口格式, 地址, 模型)。只是帮着先填好, 加完什么都能改 (跟 Windows 版一样)
    static let presets: [(name: String, kind: String, url: String, model: String)] = [
        ("DeepSeek", "openai", "https://api.deepseek.com", "deepseek-chat"),
        ("OpenAI", "openai", "https://api.openai.com/v1", ""),
        ("Claude", "anthropic", "https://api.anthropic.com", "claude-opus-5-5"),
        ("其他 OpenAI 兼容服务", "openai", "", ""),
    ]
    /// 配置改了 (设置窗口发, 翻译窗口收: 重填引擎下拉、重新注册快捷键)
    static let changed = Notification.Name("ObTransConfigChanged")

    private static let d = UserDefaults.standard

    /// 加过的服务, 顺序 = 引擎下拉里的顺序 (存成 JSON)
    static var services: [Service] {
        get { d.data(forKey: "services").flatMap { try? JSONDecoder().decode([Service].self, from: $0) } ?? [] }
        set {
            d.set(try? JSONEncoder().encode(newValue), forKey: "services")
            // 删掉了正在用的那个: 退回 Google
            if !newValue.contains(where: { $0.id == engineID }) { engineID = "google" }
            NotificationCenter.default.post(name: changed, object: nil)
        }
    }

    static func key(_ id: String) -> String { Keychain.get(id) }

    static func setKey(_ id: String, _ key: String) {
        Keychain.set(id, key)
        NotificationCenter.default.post(name: changed, object: nil)
    }

    /// 引擎下拉里的 (id, 显示名): Google 一直在最前面, 后面是加过的服务
    static var engines: [(id: String, name: String)] {
        [(id: "google", name: "Google")] + services.map { (id: $0.id, name: $0.name) }
    }

    static var engineID: String {
        get { d.string(forKey: "engine") ?? "google" }
        set { d.set(newValue, forKey: "engine") }
    }

    /// id 对应的引擎; 找不到 (被删了) 就当 Google
    static func engine(_ id: String) -> Engine {
        guard let s = services.first(where: { $0.id == id }) else { return Engine(kind: "google") }
        // 设置里的输入框每敲一下就存, 存的是原样: 用的时候再去掉首尾空白
        let t = { (v: String) in v.trimmingCharacters(in: .whitespacesAndNewlines) }
        return Engine(kind: s.kind, base_url: t(s.base_url), key: t(key(s.id)), model: t(s.model))
    }

    /// 快捷键: 键码 + Carbon 的修饰键 + 显示用的名字 (如 "⌃⌥T")。which = "hotkey" | "ocrHotkey"
    static func hotkey(_ which: String) -> (keyCode: UInt32, modifiers: UInt32, display: String)? {
        if d.object(forKey: "\(which).keyCode") == nil {
            // 默认: ⌃⌥T 弹窗, ⌃⌥O 截图翻译 (4096 = control, 2048 = option; 17 = T, 31 = O)
            return which == "hotkey" ? (17, 4096 | 2048, "⌃⌥T") : (31, 4096 | 2048, "⌃⌥O")
        }
        let code = d.integer(forKey: "\(which).keyCode")
        if code < 0 { return nil } // 清掉了
        return (UInt32(code), UInt32(d.integer(forKey: "\(which).modifiers")), d.string(forKey: "\(which).display") ?? "")
    }

    static func setHotkey(_ which: String, keyCode: Int, modifiers: UInt32, display: String) {
        d.set(keyCode, forKey: "\(which).keyCode")
        d.set(Int(modifiers), forKey: "\(which).modifiers")
        d.set(display, forKey: "\(which).display")
        NotificationCenter.default.post(name: changed, object: nil)
    }
}

/// API Key 放系统钥匙串, 不进 UserDefaults (那是明文的 plist)
enum Keychain {
    private static let service = "app.obroom.obtrans"

    static func get(_ account: String) -> String {
        let q: [String: Any] = [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service, kSecAttrAccount as String: account, kSecReturnData as String: true]
        var out: CFTypeRef?
        guard SecItemCopyMatching(q as CFDictionary, &out) == errSecSuccess, let data = out as? Data else { return "" }
        return String(decoding: data, as: UTF8.self)
    }

    static func set(_ account: String, _ value: String) {
        let q: [String: Any] = [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service, kSecAttrAccount as String: account]
        SecItemDelete(q as CFDictionary)
        guard !value.isEmpty else { return }
        var add = q
        add[kSecValueData as String] = Data(value.utf8)
        SecItemAdd(add as CFDictionary, nil)
    }
}
