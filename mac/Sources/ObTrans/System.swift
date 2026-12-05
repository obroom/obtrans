// 跟系统打交道的三样: 全局快捷键 (Carbon)、截图 OCR (系统截图 + Vision)、朗读 (AVSpeechSynthesizer)。
// 全是系统自带的, 不用下载任何东西。

import AVFoundation
import AppKit
import Carbon.HIToolbox
import Vision

// ───────────── 全局快捷键 ─────────────

/// Carbon 的 RegisterEventHotKey: 不需要「辅助功能」权限, 按下时系统直接通知
final class HotKeys {
    static let shared = HotKeys()
    private var refs: [UInt32: EventHotKeyRef] = [:]
    private var handlers: [UInt32: () -> Void] = [:]

    private init() {
        var spec = EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))
        InstallEventHandler(GetApplicationEventTarget(), { _, event, _ -> OSStatus in
            var id = EventHotKeyID()
            GetEventParameter(event, EventParamName(kEventParamDirectObject), EventParamType(typeEventHotKeyID), nil, MemoryLayout<EventHotKeyID>.size, nil, &id)
            HotKeys.shared.handlers[id.id]?()
            return noErr
        }, 1, &spec, nil, nil)
    }

    /// (重新) 注册第 id 个快捷键; key = nil 是不要了。返回 false = 被别的程序占了
    @discardableResult
    func set(_ id: UInt32, key: (keyCode: UInt32, modifiers: UInt32, display: String)?, handler: @escaping () -> Void) -> Bool {
        if let old = refs.removeValue(forKey: id) { UnregisterEventHotKey(old) }
        handlers[id] = handler
        guard let key else { return true }
        var ref: EventHotKeyRef?
        // 签名 'OBTR'
        let status = RegisterEventHotKey(key.keyCode, key.modifiers, EventHotKeyID(signature: 0x4F42_5452, id: id), GetApplicationEventTarget(), 0, &ref)
        guard status == noErr, let ref else { return false }
        refs[id] = ref
        return true
    }

    /// 录快捷键时先全松开, 不然按下现在的快捷键会直接触发
    func suspend() {
        for (_, r) in refs { UnregisterEventHotKey(r) }
        refs.removeAll()
    }

    /// NSEvent 的修饰键 → Carbon 的
    static func carbonModifiers(_ f: NSEvent.ModifierFlags) -> UInt32 {
        var m: UInt32 = 0
        if f.contains(.command) { m |= UInt32(cmdKey) }
        if f.contains(.option) { m |= UInt32(optionKey) }
        if f.contains(.control) { m |= UInt32(controlKey) }
        if f.contains(.shift) { m |= UInt32(shiftKey) }
        return m
    }
}

// ───────────── 截图 OCR ─────────────

enum OCR {
    /// 调系统的框选截图 (跟 ⌘⇧4 一样的十字光标), 截完用 Vision 识别。
    /// 回调在主线程: nil = 取消了框选。第一次用系统会要「屏幕录制」权限
    static func capture(completion: @escaping (Result<String, TransError>?) -> Void) {
        let path = NSTemporaryDirectory() + "obtrans-\(UUID().uuidString).png"
        let task = Process()
        task.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
        task.arguments = ["-i", "-x", path] // -i 框选, -x 不出快门声
        task.terminationHandler = { _ in
            let result = recognize(path)
            try? FileManager.default.removeItem(atPath: path)
            DispatchQueue.main.async { completion(result) }
        }
        do {
            try task.run()
        } catch {
            completion(.failure(TransError(message: "截图没能启动: \(error.localizedDescription)")))
        }
    }

    /// 按 Esc 取消时 screencapture 不产生文件 → nil
    private static func recognize(_ path: String) -> Result<String, TransError>? {
        guard let image = NSImage(contentsOfFile: path), let cg = image.cgImage(forProposedRect: nil, context: nil, hints: nil) else { return nil }
        let request = VNRecognizeTextRequest()
        request.recognitionLevel = .accurate
        request.recognitionLanguages = ["zh-Hans", "en-US"]
        request.usesLanguageCorrection = true
        do {
            try VNImageRequestHandler(cgImage: cg, options: [:]).perform([request])
        } catch {
            return .failure(TransError(message: "文字识别失败: \(error.localizedDescription)"))
        }
        // Vision 给的是一行一行的 (从上到下), 段落里的折行交给 core 接回去
        let lines = (request.results ?? []).compactMap { $0.topCandidates(1).first?.string }
        if lines.isEmpty { return .failure(TransError(message: "没有识别到文字")) }
        return .success(Core.mergeLines(lines.joined(separator: "\n")))
    }
}

// ───────────── 朗读 ─────────────

enum Speech {
    private static let synth = AVSpeechSynthesizer()

    /// 读 text; 正在读的时候再点 = 停
    static func toggle(_ text: String, _ lang: Lang) {
        if synth.isSpeaking {
            synth.stopSpeaking(at: .immediate)
            return
        }
        let u = AVSpeechUtterance(string: text)
        u.voice = AVSpeechSynthesisVoice(language: lang == .zh ? "zh-CN" : "en-US")
        synth.speak(u)
    }

    static func stop() {
        synth.stopSpeaking(at: .immediate)
    }
}
