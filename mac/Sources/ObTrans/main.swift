// ObTrans 的 Mac 版入口: 常驻菜单栏 (不占程序坞), 快捷键弹出翻译窗口 (带上选中的文字)、截图翻译、屏幕翻译。

import AppKit
import SwiftUI

final class AppDelegate: NSObject, NSApplicationDelegate {
    private var statusItem: NSStatusItem!
    private var popup: PopupController!
    private var settingsWindow: NSWindow?
    /// 设置是从翻译窗口的齿轮点开的 (翻译窗口为此收起了): 设置关掉后把它亮回来
    private var reshowPopup = false

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.mainMenu = editMenu()
        Config.migrateOldDomain() // 先搬设置: 搬 Key 要看设置里有哪些服务
        Config.migrateKeychain()
        popup = PopupController(openSettings: { [weak self] in
            self?.reshowPopup = true
            self?.openSettings()
        })

        statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        // 菜单栏图标: .app 里的模板图 (MenuIcon.png / @2x), 系统按深浅色染; 不在 .app 里跑 (没有资源) 就用系统的符号
        let menuIcon = NSImage(named: "MenuIcon")
        menuIcon?.isTemplate = true
        menuIcon?.accessibilityDescription = "ObTrans"
        statusItem.button?.image = menuIcon ?? NSImage(systemSymbolName: "translate", accessibilityDescription: "ObTrans")
        // 左键弹翻译窗口, 右键弹菜单 (同 Windows 版)。菜单不能一直挂着: 挂着的话左键也是弹菜单
        statusItem.button?.target = self
        statusItem.button?.action = #selector(statusItemClicked)
        statusItem.button?.sendAction(on: [.leftMouseUp, .rightMouseUp])

        registerHotkeys()
        ClipboardWatch.start() // 划词翻译要知道谁刚复制过 (选中即复制的程序)
        NotificationCenter.default.addObserver(forName: Config.changed, object: nil, queue: .main) { [weak self] _ in
            self?.registerHotkeys()
            self?.popup.reloadEngines()
            self?.popup.applyFont()
        }

        // 手动打开就把窗口亮出来 (不然只多了个菜单栏图标, 像没反应); 开机自动启动的安静地待在菜单栏
        let event = NSAppleEventManager.shared().currentAppleEvent
        let atLogin = event?.eventID == AEEventID(kAEOpenApplication)
            && event?.paramDescriptor(forKeyword: AEKeyword(keyAEPropData))?.enumCodeValue == OSType(keyAELaunchedAsLogInItem)
        if !atLogin { popup.show() }
    }

    /// 已经在运行时又双击了一次: 把窗口亮出来 (设置开着就亮设置, 不然会被翻译窗口盖住)
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows: Bool) -> Bool {
        if settingsWindow?.isVisible == true { openSettings() } else { popup.show() }
        return false
    }

    @objc private func statusItemClicked() {
        let event = NSApp.currentEvent
        // 按住 Control 点左键 = 右键, 系统的习惯
        guard event?.type == .rightMouseUp || event?.modifierFlags.contains(.control) == true else { return popup.show() }
        statusItem.menu = buildMenu() // 现建: 菜单上显示着快捷键, 设置里可能刚改过
        statusItem.button?.performClick(nil) // 菜单关掉才返回
        statusItem.menu = nil
    }

    private func buildMenu() -> NSMenu {
        let menu = NSMenu()
        func add(_ title: String, _ action: Selector, _ hotkey: String? = nil) {
            let item = menu.addItem(withTitle: hotkey.map { "\(title)　\($0)" } ?? title, action: action, keyEquivalent: "")
            item.target = self
        }
        add("翻译窗口", #selector(showPopup), Config.hotkey("hotkey")?.display)
        add("截图翻译", #selector(captureAndTranslate), Config.hotkey("ocrHotkey")?.display)
        add("屏幕翻译", #selector(screenTranslate), Config.hotkey("screenHotkey")?.display)
        menu.addItem(.separator())
        add("设置…", #selector(openSettings))
        menu.addItem(.separator())
        add("退出", #selector(quit))
        return menu
    }

    /// 输入框里的 ⌘X / ⌘C / ⌘V / ⌘A / ⌘Z 是主菜单的「编辑」菜单派下去的: 只在菜单栏的程序没有主菜单, 这些键就全不灵。
    /// 挂一个 (程序不占菜单栏, 看不见它), 动作发给当前焦点 (target = nil)
    private func editMenu() -> NSMenu {
        let edit = NSMenu(title: "编辑")
        func add(_ title: String, _ action: Selector, _ key: String, _ mods: NSEvent.ModifierFlags = .command) {
            edit.addItem(withTitle: title, action: action, keyEquivalent: key).keyEquivalentModifierMask = mods
        }
        add("撤销", Selector(("undo:")), "z")
        add("重做", Selector(("redo:")), "z", [.command, .shift])
        edit.addItem(.separator())
        add("剪切", #selector(NSText.cut(_:)), "x")
        add("拷贝", #selector(NSText.copy(_:)), "c")
        add("粘贴", #selector(NSText.paste(_:)), "v")
        add("全选", #selector(NSText.selectAll(_:)), "a")
        let main = NSMenu()
        main.addItem(withTitle: "", action: nil, keyEquivalent: "") // 第一项是程序名那一栏
        main.addItem(withTitle: "编辑", action: nil, keyEquivalent: "").submenu = edit
        return main
    }

    private func registerHotkeys() {
        HotKeys.shared.set(1, key: Config.hotkey("hotkey")) { [weak self] in self?.popup.hotkeyPressed() }
        HotKeys.shared.set(2, key: Config.hotkey("ocrHotkey")) { [weak self] in self?.popup.captureAndTranslate() }
        HotKeys.shared.set(3, key: Config.hotkey("screenHotkey")) { [weak self] in self?.popup.screenTranslate() }
    }

    @objc private func showPopup() { popup.show() }
    @objc private func captureAndTranslate() { popup.captureAndTranslate() }
    @objc private func screenTranslate() { popup.screenTranslate() }
    @objc private func quit() { NSApp.terminate(nil) }

    @objc private func openSettings() {
        if settingsWindow == nil {
            let w = NSWindow(contentViewController: NSHostingController(rootView: SettingsView()))
            w.title = "ObTrans 设置"
            w.styleMask = [.titled, .closable, .miniaturizable]
            w.isReleasedWhenClosed = false
            w.center()
            settingsWindow = w
            // 关掉时: 是从翻译窗口点开的就把它亮回来 (原文、译文都还在); 从菜单栏打开的不管
            NotificationCenter.default.addObserver(forName: NSWindow.willCloseNotification, object: w, queue: .main) { [weak self] _ in
                guard let self, self.reshowPopup else { return }
                self.reshowPopup = false
                self.popup.show(selectAll: false)
            }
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
