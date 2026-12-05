// 翻译窗口: 一个浮在最上面的小面板。
//
//   [ 原文                                  ]
//   [读][截图]         [英 → 中][引擎 ▾][翻译]
//   [ 译文                                  ]
//   [读][复制]                         [设置]
//
// Enter 翻译, Shift+Enter 换行, Esc 收起。关掉只是藏起来, 菜单栏图标还在。

import AppKit

final class PopupController: NSObject, NSTextViewDelegate {
    private let panel = NSPanel(contentRect: NSRect(x: 0, y: 0, width: 540, height: 420), styleMask: [.titled, .closable, .resizable], backing: .buffered, defer: false)
    private let inputScroll = NSTextView.scrollableTextView()
    private let outputScroll = NSTextView.scrollableTextView()
    private var input: NSTextView { inputScroll.documentView as! NSTextView }
    private var output: NSTextView { outputScroll.documentView as! NSTextView }
    /// 方向: 自动检测 / 英 → 中 / 中 → 英 (第一项的字跟着原文变, 如「自动：英 → 中」)
    private let dirPopup = NSPopUpButton()
    private let enginePopup = NSPopUpButton()
    private var copyButton: NSButton!
    private let openSettings: () -> Void

    /// 引擎下拉里各项的 id, 顺序同下拉
    private var engineIDs: [String] = []
    /// 方向下拉的三项存的值 (原文的语言), 顺序同下拉
    private static let modes = ["auto", "en", "zh"]
    /// 用户定死的原文语言; nil = 自动判断。选了就记住, 下次打开还是它 (跟 Windows 版一样)
    private var forced: Lang? { Lang(rawValue: UserDefaults.standard.string(forKey: "direction") ?? "auto") }
    /// 当前这次翻译的原文语言
    private var from: Lang = .en
    /// 译文正文 (朗读用, 不含词典释义)
    private var result = ""
    /// 第几次翻译: 晚回来的旧结果对不上号就扔掉
    private var seq = 0

    init(openSettings: @escaping () -> Void) {
        self.openSettings = openSettings
        super.init()
        build()
        reloadEngines()
    }

    private func icon(_ symbol: String, _ tip: String, _ action: Selector) -> NSButton {
        let image = NSImage(systemSymbolName: symbol, accessibilityDescription: tip) ?? NSImage()
        let b = NSButton(image: image, target: self, action: action)
        b.bezelStyle = .rounded
        b.toolTip = tip
        return b
    }

    private func build() {
        panel.title = "ObTrans"
        panel.level = .floating
        panel.isReleasedWhenClosed = false
        panel.hidesOnDeactivate = false
        panel.isFloatingPanel = true
        panel.minSize = NSSize(width: 420, height: 300)

        for (scroll, editable) in [(inputScroll, true), (outputScroll, false)] {
            scroll.borderType = .bezelBorder
            let tv = scroll.documentView as! NSTextView
            tv.isEditable = editable
            tv.isRichText = false
            tv.font = .systemFont(ofSize: 14)
            tv.textContainerInset = NSSize(width: 4, height: 6)
            tv.isAutomaticQuoteSubstitutionEnabled = false
            tv.isAutomaticDashSubstitutionEnabled = false
            tv.isAutomaticTextReplacementEnabled = false
            tv.delegate = self
        }

        dirPopup.addItems(withTitles: ["自动检测", Lang.en.label, Lang.zh.label])
        dirPopup.selectItem(at: Self.modes.firstIndex(of: UserDefaults.standard.string(forKey: "direction") ?? "auto") ?? 0)
        dirPopup.target = self
        dirPopup.action = #selector(directionChanged)
        dirPopup.toolTip = "翻译方向"
        updateAutoTitle()
        enginePopup.target = self
        enginePopup.action = #selector(engineChanged)
        enginePopup.toolTip = "翻译引擎"
        let go = NSButton(title: "翻译", target: self, action: #selector(translate))
        go.bezelStyle = .rounded
        copyButton = icon("doc.on.doc", "复制译文", #selector(copyResult))

        func spacer() -> NSView {
            let v = NSView()
            v.setContentHuggingPriority(NSLayoutConstraint.Priority(rawValue: 1), for: .horizontal) // 谁都比它更不愿意被拉宽: 多出来的宽度全给它
            return v
        }
        let bar1 = NSStackView(views: [icon("speaker.wave.2", "朗读原文", #selector(speakInput)), icon("camera.viewfinder", "截图翻译", #selector(captureAndTranslate)), icon("xmark.circle", "清空", #selector(clearAll)), spacer(), dirPopup, enginePopup, go])
        let bar2 = NSStackView(views: [icon("speaker.wave.2", "朗读译文", #selector(speakOutput)), copyButton, spacer(), icon("gearshape", "设置", #selector(showSettings))])
        // 上半截是原文框, 下半截是 按钮行 + 译文 + 按钮行; 中间是能上下拖的分隔条
        let lower = NSStackView(views: [bar1, outputScroll, bar2])
        lower.orientation = .vertical
        lower.alignment = .leading
        lower.spacing = 8
        lower.edgeInsets = NSEdgeInsets(top: 8, left: 0, bottom: 0, right: 0)
        let split = NSSplitView()
        split.isVertical = false // 上下分
        split.dividerStyle = .thin
        split.addArrangedSubview(inputScroll)
        split.addArrangedSubview(lower)
        split.translatesAutoresizingMaskIntoConstraints = false
        let content = NSView()
        content.addSubview(split)
        panel.contentView = content
        NSLayoutConstraint.activate([
            split.topAnchor.constraint(equalTo: content.topAnchor, constant: 12),
            split.bottomAnchor.constraint(equalTo: content.bottomAnchor, constant: -12),
            split.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 12),
            split.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -12),
            // 下半截三行都撑满宽度
            bar1.widthAnchor.constraint(equalTo: lower.widthAnchor),
            outputScroll.widthAnchor.constraint(equalTo: lower.widthAnchor),
            bar2.widthAnchor.constraint(equalTo: lower.widthAnchor),
            // 拖的时候每个框至少留三行字左右
            inputScroll.heightAnchor.constraint(greaterThanOrEqualToConstant: 60),
            outputScroll.heightAnchor.constraint(greaterThanOrEqualToConstant: 60),
        ])
        panel.center()
        // 位置和大小、分隔条的位置都由系统记着, 下次打开还在原处。
        // 最大化: 绿色按钮 (标题栏双击) 就是放大, 不用另做
        panel.setFrameAutosaveName("ObTransPopup")
        let saved = UserDefaults.standard.object(forKey: "NSSplitView Subview Frames ObTransSplit") != nil
        split.autosaveName = "ObTransSplit"
        if !saved {
            // 头一回: 原文四成, 译文六成
            content.layoutSubtreeIfNeeded()
            split.setPosition(split.bounds.height * 0.4, ofDividerAt: 0)
        }
    }

    /// 引擎下拉按配置重填 (Google + 设置里加过的服务)
    func reloadEngines() {
        let list = Config.engines
        engineIDs = list.map(\.id)
        enginePopup.removeAllItems()
        enginePopup.addItems(withTitles: list.map(\.name))
        enginePopup.selectItem(at: engineIDs.firstIndex(of: Config.engineID) ?? 0)
    }

    // ───────────── 显示 / 隐藏 ─────────────

    func show(selectAll: Bool = true) {
        NSApp.activate(ignoringOtherApps: true)
        panel.makeKeyAndOrderFront(nil)
        panel.makeFirstResponder(input)
        // 全选: 直接打字就替换掉上一次的内容
        if selectAll { input.selectAll(nil) }
    }

    func hide() {
        Speech.stop()
        panel.orderOut(nil)
    }

    /// 快捷键: 已经在最前面就收起, 否则亮出来
    func toggle() {
        if panel.isVisible && panel.isKeyWindow { hide() } else { show() }
    }

    // ───────────── 翻译 ─────────────

    @objc func translate() {
        let text = input.string.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        seq += 1
        let mine = seq
        from = forced ?? Core.detect(text)
        result = ""
        updateAutoTitle()
        output.string = "翻译中…"
        let engine = Config.engine(Config.engineID)
        let from = self.from
        Task { @MainActor in
            let r = await Core.translate(engine, text, from: from)
            guard mine == self.seq else { return } // 之后又翻了别的, 这个结果过期了
            switch r {
            case .success(let t):
                self.result = t.text
                self.output.string = t.dict.isEmpty ? t.text : t.text + "\n\n" + t.dict
            case .failure(let e):
                self.output.string = "⚠ " + e.message
            }
        }
    }

    /// 「自动」那一项的字带上这段原文的判断结果, 如「自动：英 → 中」
    private func updateAutoTitle() {
        dirPopup.item(at: 0)?.title = "自动：" + Core.detect(input.string).label
    }

    @objc private func directionChanged() {
        let i = dirPopup.indexOfSelectedItem
        guard Self.modes.indices.contains(i) else { return }
        UserDefaults.standard.set(Self.modes[i], forKey: "direction")
        translate() // 有原文的话按新方向重翻
    }

    /// 清空原文和译文, 还在路上的翻译作废
    @objc private func clearAll() {
        input.string = "" // 代码改的不会触发 textDidChange, 下面自己收拾
        clearResult()
        updateAutoTitle()
        panel.makeFirstResponder(input)
    }

    private func clearResult() {
        seq += 1
        result = ""
        output.string = ""
        Speech.stop()
    }

    @objc private func engineChanged() {
        let i = enginePopup.indexOfSelectedItem
        guard engineIDs.indices.contains(i) else { return }
        Config.engineID = engineIDs[i]
        translate() // 有原文的话换个引擎重翻
    }

    @objc private func speakInput() {
        let text = input.string
        guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        Speech.toggle(text, forced ?? Core.detect(text))
    }

    @objc private func speakOutput() {
        guard !result.isEmpty else { return }
        Speech.toggle(result, from.other)
    }

    @objc private func copyResult() {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(output.string, forType: .string)
        // 按钮变成勾, 一秒后变回来
        copyButton.image = NSImage(systemSymbolName: "checkmark", accessibilityDescription: "已复制")
        DispatchQueue.main.asyncAfter(deadline: .now() + 1) { [weak self] in
            self?.copyButton.image = NSImage(systemSymbolName: "doc.on.doc", accessibilityDescription: "复制译文")
        }
    }

    @objc private func showSettings() {
        hide() // 这个面板是浮在最上面的, 不收起会盖住设置窗口
        openSettings()
    }

    /// 截图翻译: 先把自己藏起来 (不然挡着要框的东西), 框完识别, 文字进原文框并翻译
    @objc func captureAndTranslate() {
        let wasVisible = panel.isVisible
        hide()
        OCR.capture { [weak self] r in
            guard let self else { return }
            switch r {
            case nil:
                if wasVisible { self.show() } // 取消了: 原来开着就亮回来
            case .success(let text):
                self.input.string = text
                self.show(selectAll: false)
                self.translate()
            case .failure(let e):
                self.seq += 1 // 作废还在路上的翻译, 免得它盖掉这条提示
                self.show()
                self.output.string = "⚠ " + e.message
            }
        }
    }

    // ───────────── 文本框的按键 ─────────────

    func textView(_ textView: NSTextView, doCommandBy selector: Selector) -> Bool {
        if selector == #selector(NSResponder.insertNewline(_:)), textView === input {
            if NSApp.currentEvent?.modifierFlags.contains(.shift) == true {
                textView.insertNewlineIgnoringFieldEditor(nil)
            } else {
                translate()
            }
            return true
        }
        if selector == #selector(NSResponder.cancelOperation(_:)) {
            hide()
            return true
        }
        return false
    }

    func textDidChange(_ notification: Notification) {
        guard (notification.object as? NSTextView) === input else { return }
        updateAutoTitle()
        // 原文删光了: 译文跟着清
        if input.string.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { clearResult() }
    }
}
