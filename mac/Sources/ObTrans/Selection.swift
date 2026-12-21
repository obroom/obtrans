// 按翻译快捷键时, 把前台程序里选中的文字取过来 (划词翻译)。阻塞, 在后台线程调。
//
// 两级, 先问后按 (同 Windows 版):
// 1. 辅助功能 (AX): 直接问焦点控件选中了什么 (kAXSelectedTextAttribute)。不按任何键、不碰剪贴板。
//    焦点控件只要答得上来就以它为准: 没选中就是没选中, 不再往下试 (编辑器里没选中时按 ⌘C 会复制整行, 那就成了误翻)。
// 2. 模拟复制: 答不上来的程序, 等用户松开快捷键的修饰键, 发 ⌘C, 等剪贴板变了读出文字, 再把剪贴板原样放回去。
//    Mac 的终端里 ⌘C 不会中断程序 (那是 ⌃C), 所以不用像 Windows 那样避开终端。
//
// 两级都要「辅助功能」权限 (读别的程序的控件、往里发按键都要)。

import AppKit
import ApplicationServices

enum Selection {
    enum Grabbed {
        case text(String)
        /// 没选中, 或者取不到
        case nothing
        /// 没有「辅助功能」权限: 两级都用不了
        case noPermission
    }

    /// 等用户松开 ⌃ / ⌥ / ⇧ / ⌘ 最多这么久 (不然程序收到的是 ⌃⌥⌘C)
    private static let releaseWait: TimeInterval = 0.6
    /// 发了 ⌘C 之后等剪贴板变化最多这么久; 没变 = 没选中 (或这个程序不认 ⌘C)
    private static let copyWait: TimeInterval = 0.5

    /// 有没有「辅助功能」权限; prompt = 没有的话弹系统的授权提示 (系统自己会控制别弹太多次)
    static func trusted(prompt: Bool) -> Bool {
        AXIsProcessTrustedWithOptions([kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: prompt] as CFDictionary)
    }

    /// recentCopy = 前台程序刚 (10 秒内) 往剪贴板写过东西、之后剪贴板没再变。
    /// 给「选中即复制」的程序用的: Claude Code 这类自己接管鼠标的终端界面, 选区是它自己画的, 终端 (和 AX) 都不知道有选区,
    /// 但它选中时已经把文字写进了剪贴板; 开了选中即复制的 iTerm2 同理。读不到选区时就用剪贴板里这段 (不用还原)
    static func grab(recentCopy: Bool) -> Grabbed {
        guard trusted(prompt: false) else { return .noPermission }
        let fromClipboard = { clean(NSPasteboard.general.string(forType: .string)) }
        let text: String?
        switch byAX() {
        case .some(.some(let t)): text = t
        case .some(.none): text = recentCopy ? fromClipboard() : nil
        case .none: text = recentCopy ? fromClipboard() : byCopy()
        }
        return text.map(Grabbed.text) ?? .nothing
    }

    /// 空白的不算
    private static func clean(_ s: String?) -> String? {
        guard let s, !s.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        return s
    }

    /// nil = 焦点控件答不上来; .some(nil) = 答了, 没选中
    private static func byAX() -> String?? {
        let system = AXUIElementCreateSystemWide()
        // 某个程序卡住了也别让用户干等 (默认要等 6 秒)
        AXUIElementSetMessagingTimeout(system, 1)
        var focused: CFTypeRef?
        guard AXUIElementCopyAttributeValue(system, kAXFocusedUIElementAttribute as CFString, &focused) == .success,
              let focused, CFGetTypeID(focused) == AXUIElementGetTypeID()
        else { return nil }
        var selected: CFTypeRef?
        guard AXUIElementCopyAttributeValue(focused as! AXUIElement, kAXSelectedTextAttribute as CFString, &selected) == .success,
              let s = selected as? String
        else { return nil }
        return .some(clean(s))
    }

    private static func byCopy() -> String? {
        // 用户的手指还按着快捷键的 ⌃⌥: 这时发 ⌘C, 程序收到的是 ⌃⌥⌘C。先等他松开
        let held: CGEventFlags = [.maskControl, .maskAlternate, .maskShift, .maskCommand]
        let start = Date()
        while !CGEventSource.flagsState(.combinedSessionState).intersection(held).isEmpty, Date().timeIntervalSince(start) < releaseWait {
            Thread.sleep(forTimeInterval: 0.01)
        }

        let pb = NSPasteboard.general
        // 先把剪贴板存下来 (每一项的每种格式), 复制完原样放回去
        let saved = (pb.pasteboardItems ?? []).map { item in item.types.compactMap { t in item.data(forType: t).map { (t, $0) } } }
        let before = pb.changeCount
        // privateState: 发出去的键只带我们给的 ⌘, 不掺上用户还按着的键
        let source = CGEventSource(stateID: .privateState)
        let c: CGKeyCode = 8 // kVK_ANSI_C
        for down in [true, false] {
            let e = CGEvent(keyboardEventSource: source, virtualKey: c, keyDown: down)
            e?.flags = .maskCommand
            e?.post(tap: .cghidEventTap)
        }

        let wait = Date()
        while pb.changeCount == before {
            if Date().timeIntervalSince(wait) > copyWait { return nil } // 剪贴板没动过, 不用放回
            Thread.sleep(forTimeInterval: 0.01)
        }
        // 序号一变程序可能还在往里写 (一次复制写好几种格式): 稍等一下再读
        Thread.sleep(forTimeInterval: 0.03)
        let text = clean(pb.string(forType: .string))
        pb.clearContents()
        let items = saved.map { formats -> NSPasteboardItem in
            let item = NSPasteboardItem()
            for (t, data) in formats { item.setData(data, forType: t) }
            return item
        }
        if !items.isEmpty { pb.writeObjects(items) }
        ClipboardWatch.ignore(pb.changeCount) // 放回去这一下不算前台程序复制的
        return text
    }
}

/// 记着谁最近往剪贴板里写过东西 (Mac 的剪贴板没有「写入」通知, 只能隔一会儿看一眼序号)
enum ClipboardWatch {
    private static let lock = NSLock()
    private static var seen = NSPasteboard.general.changeCount
    private static var ignored = -1
    /// (什么时候, 前台程序的 pid, 那时的序号)
    private static var last: (at: Date, pid: pid_t, count: Int)?
    private static var timer: Timer?

    static func start() {
        timer = Timer.scheduledTimer(withTimeInterval: 0.5, repeats: true) { _ in
            let count = NSPasteboard.general.changeCount
            lock.lock()
            defer { lock.unlock() }
            guard count != seen else { return }
            seen = count
            if count != ignored, let pid = NSWorkspace.shared.frontmostApplication?.processIdentifier {
                last = (Date(), pid, count)
            }
        }
    }

    static func ignore(_ count: Int) {
        lock.lock()
        ignored = count
        lock.unlock()
    }

    /// pid 这个程序 10 秒内刚复制过、之后剪贴板没再变。每段复制只用一次, 这里就拿走
    static func takeRecent(by pid: pid_t) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        guard let l = last else { return false }
        last = nil
        return l.pid == pid && Date().timeIntervalSince(l.at) < 10 && l.count == NSPasteboard.general.changeCount
    }
}
