// ObTrans 的 Mac 版入口: 常驻菜单栏 (不占程序坞), 快捷键弹出翻译窗口。

import AppKit
import SwiftUI

final class AppDelegate: NSObject, NSApplicationDelegate {
    private var statusItem: NSStatusItem!
    private var popup: PopupController!
    private var settingsWindow: NSWindow?

    func applicationDidFinishLaunching(_ notification: Notification) {
        popup = PopupController(openSettings: { [weak self] in self?.openSettings() })

        statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        statusItem.button?.image = NSImage(systemSymbolName: "translate", accessibilityDescription: "ObTrans") ?? NSImage(systemSymbolName: "character.bubble", accessibilityDescription: "ObTrans")
        statusItem.menu = buildMenu()

        registerHotkeys()
        NotificationCenter.default.addObserver(forName: Config.changed, object: nil, queue: .main) { [weak self] _ in
            self?.registerHotkeys()
            self?.statusItem.menu = self?.buildMenu() // 菜单上显示着快捷键
            self?.popup.reloadEngines()
        }

        // 头一回启动把窗口亮出来 (不然只多了个菜单栏图标, 不知道怎么用); 以后都安静地待在菜单栏
        if !UserDefaults.standard.bool(forKey: "launchedBefore") {
            UserDefaults.standard.set(true, forKey: "launchedBefore")
            popup.show()
        }
    }

    private func buildMenu() -> NSMenu {
        let menu = NSMenu()
        func add(_ title: String, _ action: Selector, _ hotkey: String? = nil) {
            let item = menu.addItem(withTitle: hotkey.map { "\(title)　\($0)" } ?? title, action: action, keyEquivalent: "")
            item.target = self
        }
        add("翻译窗口", #selector(showPopup), Config.hotkey("hotkey")?.display)
        add("截图翻译", #selector(captureAndTranslate), Config.hotkey("ocrHotkey")?.display)
        menu.addItem(.separator())
        add("设置…", #selector(openSettings))
        menu.addItem(.separator())
        add("退出", #selector(quit))
        return menu
    }

    private func registerHotkeys() {
        HotKeys.shared.set(1, key: Config.hotkey("hotkey")) { [weak self] in self?.popup.toggle() }
        HotKeys.shared.set(2, key: Config.hotkey("ocrHotkey")) { [weak self] in self?.popup.captureAndTranslate() }
    }

    @objc private func showPopup() { popup.show() }
    @objc private func captureAndTranslate() { popup.captureAndTranslate() }
    @objc private func quit() { NSApp.terminate(nil) }

    @objc private func openSettings() {
        if settingsWindow == nil {
            let w = NSWindow(contentViewController: NSHostingController(rootView: SettingsView()))
            w.title = "ObTrans 设置"
            w.styleMask = [.titled, .closable, .miniaturizable]
            w.isReleasedWhenClosed = false
            w.center()
            settingsWindow = w
        }
        NSApp.activate(ignoringOtherApps: true)
        settingsWindow?.makeKeyAndOrderFront(nil)
    }
}

let app = NSApplication.shared
let delegate = AppDelegate()
app.delegate = delegate
app.setActivationPolicy(.accessory) // 不占程序坞, 只有菜单栏图标 (Info.plist 里的 LSUIElement 是同一个意思)
app.run()
