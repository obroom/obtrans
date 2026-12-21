// 翻译窗口: 一个浮在最上面的小面板。
//
//   [ 原文                                 ✕]
//   [读][截图]         [英 → 中][引擎 ▾][翻译]
//   [ 译文                                  ]
//   [读][复制]                         [设置]
//
// Enter 翻译, Shift+Enter 换行, Esc 收起。关掉只是藏起来, 菜单栏图标还在。

import AppKit

/// 复制按钮点了以后显示成勾多久 (秒), 再变回复制图标。所有复制按钮都用它 (B哥 2026-12-20 定 1 秒, ob 系列统一)
let copiedFor: TimeInterval = 1

final class PopupController: NSObject, NSTextViewDelegate {
    private let panel = NSPanel(contentRect: NSRect(x: 0, y: 0, width: 540, height: 420), styleMask: [.titled, .closable, .resizable], backing: .buffered, defer: false)
    private let inputScroll = NSTextView.scrollableTextView()
    /// 原文框 + 右上角的 ✕
    private let inputBox = NSView()
    private let outputScroll = NSTextView.scrollableTextView()
    private var input: NSTextView { inputScroll.documentView as! NSTextView }
    private var output: NSTextView { outputScroll.documentView as! NSTextView }
    /// 方向: 自动检测 / 英 → 中 / 中 → 英 (第一项的字跟着原文变, 如「自动：英 → 中」)
    private let dirPopup = NSPopUpButton()
    private let enginePopup = NSPopUpButton()
    private var copyButton: NSButton!
    /// 原文框里右上角的 ✕: 有字才出, 点了清空原文和译文
    private var clearButton: NSButton!
    /// 第几次点复制: 连点几下以最后一下为准重新计时
    private var copyTick = 0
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
    /// 第几次取选区, 和是不是还在等它 (超时之后才回来的不要)
    private var grabSeq = 0
    private var grabbing = false
    /// 这次启动里提示过要「辅助功能」权限了 (不每按一次都说)
    private var hintedPermission = false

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
        clearButton = NSButton(image: NSImage(systemSymbolName: "xmark.circle.fill", accessibilityDescription: "清空") ?? NSImage(), target: self, action: #selector(clearAll))
        clearButton.isBordered = false
        clearButton.contentTintColor = .tertiaryLabelColor
        clearButton.toolTip = "清空"
        clearButton.translatesAutoresizingMaskIntoConstraints = false
        // ✕ 和原文框一起放进一个容器, 盖在框的右上角 (不在文字里, 不跟着滚); 框的右边让出一条, 长文字不钻到它底下
        inputScroll.translatesAutoresizingMaskIntoConstraints = false
        inputBox.addSubview(inputScroll)
        inputBox.addSubview(clearButton)
        inputScroll.automaticallyAdjustsContentInsets = false
        inputScroll.contentInsets = NSEdgeInsets(top: 0, left: 0, bottom: 0, right: 22)
        inputScroll.backgroundColor = .textBackgroundColor
        applyFont()
        updateClear()

        func spacer() -> NSView {
            let v = NSView()
            v.setContentHuggingPriority(NSLayoutConstraint.Priority(rawValue: 1), for: .horizontal) // 谁都比它更不愿意被拉宽: 多出来的宽度全给它
            return v
        }
        let bar1 = NSStackView(views: [icon("speaker.wave.2", "朗读原文", #selector(speakInput)), icon("camera.viewfinder", "截图翻译", #selector(captureAndTranslate)), spacer(), dirPopup, enginePopup, go])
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
        split.addArrangedSubview(inputBox)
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
            // ✕ 比框小一圈, 离边框留空
            inputScroll.topAnchor.constraint(equalTo: inputBox.topAnchor),
            inputScroll.bottomAnchor.constraint(equalTo: inputBox.bottomAnchor),
            inputScroll.leadingAnchor.constraint(equalTo: inputBox.leadingAnchor),
            inputScroll.trailingAnchor.constraint(equalTo: inputBox.trailingAnchor),
            clearButton.topAnchor.constraint(equalTo: inputScroll.topAnchor, constant: 5),
            clearButton.trailingAnchor.constraint(equalTo: inputScroll.trailingAnchor, constant: -5),
            clearButton.widthAnchor.constraint(equalToConstant: 16),
            clearButton.heightAnchor.constraint(equalToConstant: 16),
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

    /// 两个框的字号 (设置里调) 和原文框空着时的灰色提示字
    func applyFont() {
        let font = NSFont.systemFont(ofSize: CGFloat(Config.fontSize))
        input.font = font
        output.font = font
        // NSTextView 没有公开的提示字接口, 这个属性系统自己的控件也在用
        input.setValue(NSAttributedString(string: "输入要翻译的文字，按 Enter 翻译（Shift+Enter 换行）", attributes: [.font: font, .foregroundColor: NSColor.placeholderTextColor]), forKey: "placeholderAttributedString")
        input.needsDisplay = true
    }

    /// 原文框有字才出 ✕
    private func updateClear() {
        clearButton.isHidden = input.string.isEmpty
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

    /// 翻译快捷键: 窗口在最前面就收起; 否则先把前台程序里选中的文字取过来 (划词翻译), 再弹窗口。
    /// 取选区在后台 (问 AX / 等用户松开按键 / 等剪贴板, 都会等), 取完回主线程
    func hotkeyPressed() {
        if panel.isVisible && panel.isKeyWindow { return hide() }
        // 前台是我们自己 (设置窗口): 没有别的程序的选区可取
        guard let front = NSWorkspace.shared.frontmostApplication, front.processIdentifier != getpid() else { return show() }
        grabSeq += 1
        grabbing = true
        let mine = grabSeq
        let recent = ClipboardWatch.takeRecent(by: front.processIdentifier)
        // 保底: 某个程序卡住了 AX 查询, 也别让用户干等
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) { [weak self] in self?.onSelection(mine, .nothing) }
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let got = Selection.grab(recentCopy: recent)
            DispatchQueue.main.async { self?.onSelection(mine, got) }
        }
    }

    /// 取选区有结果了 (或等太久了)。有选中的文字就放进原文框直接翻, 没有就照常弹窗口
    private func onSelection(_ n: Int, _ got: Selection.Grabbed) {
        guard grabbing, n == grabSeq else { return } // 过期的结果
        grabbing = false
        switch got {
        case .text(let t):
            openText(t)
        case .nothing:
            show()
        case .noPermission:
            show()
            // 取不到的原因说清楚 (不然用户只看到「选了没反应」); 写在译文框里, 不弹对话框打断
            guard !hintedPermission else { return }
            hintedPermission = true
            _ = Selection.trusted(prompt: true)
            seq += 1 // 作废还在路上的翻译, 免得它盖掉这条提示
            result = ""
            output.string = "提示：划词翻译要「辅助功能」权限，才读得到别的程序里选中的文字。\n请在「系统设置 → 隐私与安全性 → 辅助功能」里打开 ObTrans。没有这个权限也能用，只是按快捷键时不会带入选中的文字。"
        }
    }

    /// 把一段文字放进原文框, 亮出窗口, 直接翻 (划词、截图翻译的结果)
    func openText(_ text: String) {
        input.string = text
        updateClear()
        show(selectAll: false) // 这回是来看的, 不要全选的那片蓝
        input.setSelectedRange(NSRange(location: (input.string as NSString).length, length: 0))
        translate()
    }

    /// 截图 / 屏幕翻译没成 (没认出字 / 翻译出错): 亮出窗口, 原因写在译文框里
    func ocrFailed(_ message: String) {
        seq += 1 // 作废还在路上的翻译, 免得它盖掉这条提示
        result = ""
        show()
        output.string = "⚠ " + message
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
        updateClear()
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
        // 按钮变成勾, copiedFor 后变回来 (连点以最后一下为准: 计数对不上的回调不复原)
        copyTick += 1
        let tick = copyTick
        copyButton.image = NSImage(systemSymbolName: "checkmark", accessibilityDescription: "已复制")
        DispatchQueue.main.asyncAfter(deadline: .now() + copiedFor) { [weak self] in
            guard let self, self.copyTick == tick else { return }
            self.copyButton.image = NSImage(systemSymbolName: "doc.on.doc", accessibilityDescription: "复制译文")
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
            case .success(let text): self.openText(text)
            case .failure(let e): self.ocrFailed(e.message)
            }
        }
    }

    /// 屏幕翻译: 框一块, 译文直接盖在屏幕上原文的位置 (InPlace.swift)。
    /// 先把自己藏起来、上一张译文关掉 (不然会被截进去), 等它们从屏幕上消失再冻结画面
    func screenTranslate() {
        let wasVisible = panel.isVisible
        hide()
        let hadPin = InPlace.close()
        DispatchQueue.main.asyncAfter(deadline: .now() + (wasVisible || hadPin ? 0.2 : 0)) { [weak self] in
            ScreenSelect.start { r in
                guard let self else { return }
                switch r {
                case nil:
                    if wasVisible { self.show() } // 取消了: 原来开着就亮回来
                case .success(let picked):
                    InPlace.show(picked, failed: { [weak self] in self?.ocrFailed($0) }, openText: { [weak self] in self?.openText($0) })
                case .failure(let e):
                    self.ocrFailed(e.message)
                }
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
        updateClear()
        // 原文删光了: 译文跟着清
        if input.string.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { clearResult() }
    }
}
