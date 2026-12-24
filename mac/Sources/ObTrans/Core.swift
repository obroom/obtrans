// 翻译逻辑的 Swift 这一头: 调 Rust 的 obtrans-core 拼请求 / 解析响应, 请求用 URLSession 发 (自动跟随系统代理)。
// 另外是配置: 全放 UserDefaults (API Key 也是, 按服务 id 存在 "keys" 里)。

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

/// OCR 认出的一行和它在图里的位置 (像素, 左上角 + 宽高)。字段名跟 Rust 那边对着
struct OcrLine: Codable {
    var text: String
    var x, y, w, h: Double
}

/// 屏幕上的一段: 位置连着的几行接成的一句话和外框; line_h = 原文的行高, lines = 占了几行
struct Block: Codable {
    var text: String
    var x, y, w, h: Double
    var line_h: Double
    var lines: Int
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
        /// 最多等几秒, 从发出去到收完整个响应
        let timeout: Int
    }

    /// 原文是一个英文单词时查英美音标 (有道词典的接口, 跟用哪个翻译引擎无关); 别的情况或查不到是 nil
    private static func phonetic(_ text: String, from: Lang) async -> String? {
        guard from == .en else { return nil }
        let json = take(obtrans_phonetic_request(text))
        guard !json.isEmpty, let req = try? JSONDecoder().decode(Req.self, from: Data(json.utf8)), let url = URL(string: req.url) else { return nil }
        var r = URLRequest(url: url)
        r.httpMethod = "POST"
        r.httpBody = Data(req.body.utf8)
        r.timeoutInterval = Double(req.timeout)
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
        await send(engine) { obtrans_requests($0, text, from.rawValue) }
    }

    /// 设置里的「测试」: 翻一个 hello, 只等 10 秒 (不查音标, 免得把它的时间也算进来)
    static func test(_ engine: Engine) async -> Result<Translation, TransError> {
        await send(engine, timeout: 10) { obtrans_requests($0, "hello", Lang.en.rawValue) }
    }

    /// 屏幕翻译: 一行是一段, 译文也一行对一行, 不管原文是什么语言都译成中文
    static func translateLines(_ engine: Engine, _ text: String) async -> Result<Translation, TransError> {
        await send(engine) { obtrans_line_requests($0, text) }
    }

    /// OCR 的行按位置归成段 (像素, 左上角原点)
    static func blocks(_ lines: [OcrLine]) -> [Block] {
        guard let json = try? JSONEncoder().encode(lines) else { return [] }
        return (try? JSONDecoder().decode([Block].self, from: Data(take(obtrans_blocks(String(decoding: json, as: UTF8.self))).utf8))) ?? []
    }

    /// make = 用引擎的 JSON 向 core 要请求; 挨个发, 结果接起来。timeout = 每个请求最多等几秒, 不给就用 core 按长度算好的
    private static func send(_ engine: Engine, timeout: Int? = nil, _ make: (String) -> UnsafeMutablePointer<CChar>?) async -> Result<Translation, TransError> {
        guard let engineJSON = try? JSONEncoder().encode(engine),
              let reqs = try? JSONDecoder().decode([Req].self, from: Data(take(make(String(decoding: engineJSON, as: UTF8.self))).utf8)),
              !reqs.isEmpty
        else { return .failure(TransError(message: "引擎配置不对")) }

        var parts: [Translation] = []
        for req in reqs {
            guard let url = URL(string: req.url) else { return .failure(TransError(message: "接口地址不对: \(req.url)")) }
            var r = URLRequest(url: url)
            r.httpMethod = "POST"
            r.httpBody = Data(req.body.utf8)
            let limit = timeout ?? req.timeout
            r.timeoutInterval = Double(limit)
            for h in req.headers where h.count == 2 { r.setValue(h[1], forHTTPHeaderField: h[0]) }
            // timeoutInterval 只管「多久没收到新数据」, 有的服务一边想一边发空行, 永远不超时: 总时间另外掐表
            let job = Task { [r] in try await URLSession.shared.data(for: r) }
            let timer = Task {
                try await Task.sleep(nanoseconds: UInt64(limit) * 1_000_000_000)
                job.cancel()
            }
            defer { timer.cancel() }
            let data: Data, response: URLResponse
            do {
                (data, response) = try await job.value
            } catch let e as URLError where e.code == .timedOut || e.code == .cancelled {
                return .failure(TransError(message: "超过 \(limit) 秒没有结果, 这个模型 (引擎) 的连接速度不行, 换一个试试, 或检查网络和代理"))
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
/// Key 不在这里, 单独按 id 存 (见 Config.key)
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

    /// 各服务的 API Key: [服务 id: Key], 跟别的设置一样存在 UserDefaults 里 (明文)
    private static var keys: [String: String] { d.dictionary(forKey: "keys") as? [String: String] ?? [:] }

    static func key(_ id: String) -> String { keys[id] ?? "" }

    /// key 为空 = 删掉
    static func setKey(_ id: String, _ key: String) {
        var all = keys
        all[id] = key.isEmpty ? nil : key
        d.set(all, forKey: "keys")
        NotificationCenter.default.post(name: changed, object: nil)
    }

    /// 包标识从 app.obroom.obtrans 改成了 com.obroom.ObTrans (跟别的 ob 程序一样), UserDefaults 跟着包标识走:
    /// 第一次启动把旧标识下的设置拷过来 (新的这边已经有的不盖)。旧的留着不删
    static func migrateOldDomain() {
        guard !d.bool(forKey: "migratedOldDomain") else { return }
        for (k, v) in d.persistentDomain(forName: "app.obroom.obtrans") ?? [:] where d.object(forKey: k) == nil {
            d.set(v, forKey: k)
        }
        d.set(true, forKey: "migratedOldDomain")
    }

    /// 老版本把 Key 放在系统钥匙串里: 第一次启动时搬过来, 钥匙串里的删掉。只搬一次
    static func migrateKeychain() {
        guard !d.bool(forKey: "keysMigrated") else { return }
        d.set(true, forKey: "keysMigrated")
        for s in services {
            let old = Keychain.take(s.id)
            if !old.isEmpty, key(s.id).isEmpty { setKey(s.id, old) }
        }
    }

    /// 引擎下拉里的 (id, 显示名): Google 一直在最前面, 后面是加过的服务
    static var engines: [(id: String, name: String)] {
        [(id: "google", name: "Google")] + services.map { (id: $0.id, name: $0.name) }
    }

    /// 设置里能选的字号
    static let fontSizes = [12, 13, 14, 15, 16, 18, 20, 24, 28]

    /// 翻译窗口里原文、译文两个框的字号; 界面上的按钮、菜单不跟着变
    static var fontSize: Int {
        get { d.integer(forKey: "fontSize") > 0 ? d.integer(forKey: "fontSize") : 14 }
        set {
            d.set(newValue, forKey: "fontSize")
            NotificationCenter.default.post(name: changed, object: nil)
        }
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

    /// 快捷键: 键码 + Carbon 的修饰键 + 显示用的名字 (如 "⌃⌥T")。which = "hotkey" | "ocrHotkey" | "screenHotkey"
    static func hotkey(_ which: String) -> (keyCode: UInt32, modifiers: UInt32, display: String)? {
        if d.object(forKey: "\(which).keyCode") == nil {
            // 默认: ⌃⌥T 弹窗, ⌃⌥O 截图翻译, ⌃⌥P 屏幕翻译 (4096 = control, 2048 = option; 17 = T, 31 = O, 35 = P)
            switch which {
            case "hotkey": return (17, 4096 | 2048, "⌃⌥T")
            case "ocrHotkey": return (31, 4096 | 2048, "⌃⌥O")
            default: return (35, 4096 | 2048, "⌃⌥P")
            }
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

/// 老版本存 Key 的地方 (系统钥匙串), 只剩搬家用 (Config.migrateKeychain)
enum Keychain {
    private static let service = "app.obroom.obtrans" // 老的包标识, 当时用它当钥匙串的服务名

    /// 取出 account 的 Key 并从钥匙串里删掉; 没有就是空串
    static func take(_ account: String) -> String {
        let q: [String: Any] = [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service, kSecAttrAccount as String: account]
        var read = q
        read[kSecReturnData as String] = true
        var out: CFTypeRef?
        guard SecItemCopyMatching(read as CFDictionary, &out) == errSecSuccess, let data = out as? Data else { return "" }
        SecItemDelete(q as CFDictionary)
        return String(decoding: data, as: UTF8.self)
    }
}
