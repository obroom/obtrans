// 设置窗口 (SwiftUI), 三页: 常规 (快捷键、开机启动) / 翻译引擎 / 关于。改了马上存。
// 翻译引擎页跟 Windows 版一样: Google 内置, 下面是自己加的 AI 服务, 只分接口格式不分厂家。

import AppKit
import ServiceManagement
import SwiftUI

struct SettingsView: View {
    var body: some View {
        TabView {
            GeneralTab().tabItem { Text("常规") }
            EnginesTab().tabItem { Text("翻译引擎") }
            AboutTab().tabItem { Text("关于") }
        }
        .padding(16)
        .frame(width: 640, height: 400)
    }
}

private func trimmed(_ s: String) -> String { s.trimmingCharacters(in: .whitespacesAndNewlines) }

private struct GeneralTab: View {
    @State private var autostart = SMAppService.mainApp.status == .enabled

    var body: some View {
        Form {
            LabeledContent("翻译窗口") { HotkeyRecorder(which: "hotkey").frame(width: 210, height: 28) }
            LabeledContent("截图翻译") { HotkeyRecorder(which: "ocrHotkey").frame(width: 210, height: 28) }
            Toggle("开机启动", isOn: $autostart)
                .onChange(of: autostart) { on in
                    do {
                        if on { try SMAppService.mainApp.register() } else { try SMAppService.mainApp.unregister() }
                    } catch {
                        // 没设成 (比如 app 不在「应用程序」里): 开关拨回系统的实际状态
                        autostart = SMAppService.mainApp.status == .enabled
                    }
                }
        }
        .padding(12)
    }
}

// ───────────── 翻译引擎 ─────────────

/// 左边服务列表 (底下 ＋ / −), 右边编辑选中的那个: macOS 自己「账户」类设置的样子
private struct EnginesTab: View {
    @State private var services = Config.services
    @State private var selection: String?
    @State private var confirmDelete = false

    var body: some View {
        HStack(alignment: .top, spacing: 16) {
            VStack(alignment: .leading, spacing: 6) {
                List(services, selection: $selection) { s in Text(s.name) }
                    .frame(width: 180)
                HStack(spacing: 8) {
                    Menu {
                        ForEach(Config.presets.indices, id: \.self) { i in
                            Button(Config.presets[i].name) { add(i) }
                        }
                    } label: {
                        Image(systemName: "plus")
                    }
                    .menuStyle(.borderlessButton)
                    .fixedSize()
                    Button { confirmDelete = true } label: { Image(systemName: "minus") }
                        .buttonStyle(.borderless)
                        .disabled(selection == nil)
                }
                Text("Google 内置，一直可用").font(.footnote).foregroundStyle(.secondary)
            }
            if let i = services.firstIndex(where: { $0.id == selection }) {
                // .id: 换了选中的服务, 表单 (连同里面的 Key) 重新建
                ServiceForm(service: $services[i]).id(services[i].id)
            } else {
                Text(services.isEmpty ? "点左下角的 ＋，添加 DeepSeek、OpenAI、Claude，或者任何 OpenAI 兼容的服务。" : "选左边的一个服务来编辑。")
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .onChange(of: services) { Config.services = $0 }
        .confirmationDialog("删除这个服务？", isPresented: $confirmDelete) {
            Button("删除", role: .destructive) { remove() }
        }
    }

    private func add(_ i: Int) {
        let p = Config.presets[i]
        let s = Service(id: UUID().uuidString, name: p.name, kind: p.kind, base_url: p.url, model: p.model)
        services.append(s)
        selection = s.id
    }

    private func remove() {
        guard let id = selection else { return }
        Keychain.set(id, "")
        selection = nil
        services.removeAll { $0.id == id }
    }
}

private struct ServiceForm: View {
    @Binding var service: Service
    @State private var key = ""
    @State private var testing = false
    @State private var testResult = ""

    var body: some View {
        Form {
            TextField("名称", text: $service.name)
            Picker("接口格式", selection: $service.kind) {
                Text("OpenAI 兼容").tag("openai")
                Text("Anthropic").tag("anthropic")
            }
            TextField("接口地址", text: $service.base_url, prompt: Text("https://…"))
            SecureField("API Key", text: $key, prompt: Text("存在系统钥匙串里"))
            TextField("模型", text: $service.model, prompt: Text("以服务商文档里的名字为准"))
            HStack {
                Button(testing ? "测试中…" : "测试") { test() }.disabled(testing)
                Text(testResult).font(.footnote).foregroundStyle(.secondary).textSelection(.enabled)
            }
            Text("DeepSeek、OpenAI、本机的模型 (Ollama 等) 都选「OpenAI 兼容」，Claude 选「Anthropic」。")
                .font(.footnote).foregroundStyle(.secondary)
        }
        .onAppear { key = Config.key(service.id) }
        // 每改一下就存: 不依赖「窗口关闭」这类不一定来的时机
        .onChange(of: key) { Config.setKey(service.id, trimmed($0)) }
    }

    private func test() {
        testing = true
        testResult = ""
        let engine = Engine(kind: service.kind, base_url: trimmed(service.base_url), key: trimmed(key), model: trimmed(service.model))
        Task { @MainActor in
            switch await Core.translate(engine, "hello", from: .en) {
            case .success(let t): testResult = "成功：hello → " + (t.text.split(separator: "\n").first.map(String.init) ?? "")
            case .failure(let e): testResult = "失败：" + e.message
            }
            testing = false
        }
    }
}

// ───────────── 关于 ─────────────

private let repoURL = "https://github.com/obroom/obtrans"
/// 检查更新用 GitHub 的「最新发布」接口, 不用自己的网站
private let releasesAPI = "https://api.github.com/repos/obroom/obtrans/releases/latest"
private let releasesURL = "https://github.com/obroom/obtrans/releases/latest"
/// 我们的其他程序 (效率搭档), 跟 Windows 版同一份
private let siblings = [
    ("HotKit", "https://hotkit.app", "心流工具箱：轻巧、顺手、随心。"),
    ("ObCommander", "https://obcommander.com", "双栏文件管理器：高效、通达、专注。"),
    ("ObEdit", "https://obedit.obroom.com", "更好的编辑器：轻巧、秒开、流畅。"),
    ("ObCleaner", "https://github.com/obroom/obcleaner", "系统清理：清垃圾、卸干净、解文件锁。"),
]

private struct AboutTab: View {
    private let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "0.0.0"
    @State private var status = "中英互译 · 截图翻译 · 朗读"
    @State private var checking = false
    @State private var newer = false

    var body: some View {
        Form {
            Section("关于") {
                LabeledContent {
                    HStack {
                        if newer {
                            Button("下载") { open(releasesURL) }
                        } else {
                            Button(checking ? "正在检查…" : "检查更新") { check() }.disabled(checking)
                        }
                        Button("GitHub") { open(repoURL) }
                    }
                } label: {
                    Text("ObTrans \(version)")
                    Text(status)
                }
            }
            Section("效率搭档") {
                ForEach(siblings, id: \.0) { s in
                    LabeledContent {
                        Button("官网") { open(s.1) }
                    } label: {
                        Text(s.0)
                        Text(s.2)
                    }
                }
            }
        }
        .formStyle(.grouped)
    }

    private func open(_ url: String) {
        if let u = URL(string: url) { NSWorkspace.shared.open(u) }
    }

    /// "v1.2.3" → [1, 2, 3]
    private static func parts(_ v: String) -> [Int] {
        v.trimmingCharacters(in: CharacterSet(charactersIn: "vV ")).split(separator: ".").map { Int($0) ?? 0 }
    }

    private func check() {
        checking = true
        Task { @MainActor in
            defer { checking = false }
            guard let url = URL(string: releasesAPI),
                  let (data, resp) = try? await URLSession.shared.data(from: url),
                  (resp as? HTTPURLResponse)?.statusCode == 200,
                  let tag = (try? JSONSerialization.jsonObject(with: data) as? [String: Any])?["tag_name"] as? String
            else {
                status = "检查更新失败，请稍后再试"
                return
            }
            newer = Self.parts(version).lexicographicallyPrecedes(Self.parts(tag))
            status = newer ? "有新版本 \(tag)：下载后替换「应用程序」里的 ObTrans 即可" : "已经是最新版本"
        }
    }
}

// ───────────── 录快捷键的按钮 ─────────────

/// 快捷键框 + 右边的 ✕ (有快捷键时才显示, 点了清除)。跟 Windows 版一样三种样子:
/// 有快捷键 = 名字 + ✕; 没有 = 「点击设置快捷键」; 录制中 = 「按键盘设置快捷键」, 点别处就取消
private struct HotkeyRecorder: NSViewRepresentable {
    let which: String
    func makeNSView(context: Context) -> HotkeyField { HotkeyField(which: which) }
    func updateNSView(_ nsView: HotkeyField, context: Context) {}
}

final class HotkeyField: NSStackView {
    private let recorder: RecorderButton
    private let clear: NSButton
    private let which: String
    private var observer: NSObjectProtocol?

    init(which: String) {
        self.which = which
        recorder = RecorderButton(which: which)
        clear = NSButton(image: NSImage(systemSymbolName: "xmark.circle.fill", accessibilityDescription: "清除快捷键") ?? NSImage(), target: nil, action: nil)
        super.init(frame: .zero)
        clear.isBordered = false
        clear.toolTip = "清除快捷键"
        clear.target = self
        clear.action = #selector(clearHotkey)
        orientation = .horizontal
        spacing = 4
        addArrangedSubview(recorder)
        addArrangedSubview(clear)
        refresh()
        // 清除 / 录完都会发「配置改了」: 框里的字和 ✕ 跟着变
        observer = NotificationCenter.default.addObserver(forName: Config.changed, object: nil, queue: .main) { [weak self] _ in self?.refresh() }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    deinit {
        if let observer { NotificationCenter.default.removeObserver(observer) }
    }

    private func refresh() {
        recorder.refresh()
        clear.isHidden = Config.hotkey(which) == nil
    }

    @objc private func clearHotkey() {
        Config.setHotkey(which, keyCode: -1, modifiers: 0, display: "")
    }
}

/// 点一下进入录制, 再按的组合键就是新的快捷键
final class RecorderButton: NSButton {
    private let which: String
    private var recording = false { didSet { refresh() } }
    /// 录制中点了鼠标: 点的不是自己就取消
    private var clickMonitor: Any?

    init(which: String) {
        self.which = which
        super.init(frame: .zero)
        bezelStyle = .rounded
        target = self
        action = #selector(start)
        refresh()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    func refresh() {
        title = recording ? "按键盘设置快捷键" : (Config.hotkey(which)?.display ?? "点击设置快捷键")
        // 录制中蓝字, 没设灰字
        contentTintColor = recording ? .controlAccentColor : (Config.hotkey(which) == nil ? .secondaryLabelColor : nil)
    }

    @objc private func start() {
        guard !recording else { return }
        HotKeys.shared.suspend() // 不然按下现在的快捷键会直接触发
        recording = true
        window?.makeFirstResponder(self)
        // 点窗口里别的地方 (空白处也算) 就不录了: 空白处不会抢走焦点, resignFirstResponder 等不到, 得自己看
        clickMonitor = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown]) { [weak self] e in
            if let self, self.recording, e.window !== self.window || !self.bounds.contains(self.convert(e.locationInWindow, from: nil)) {
                self.finish()
            }
            return e
        }
    }

    /// 录完 / 不录了: 发一声「配置改了」, 让快捷键重新注册上
    private func finish() {
        if let m = clickMonitor {
            NSEvent.removeMonitor(m)
            clickMonitor = nil
        }
        recording = false
        NotificationCenter.default.post(name: Config.changed, object: nil)
    }

    override var acceptsFirstResponder: Bool { true }

    override func resignFirstResponder() -> Bool {
        if recording { finish() }
        return super.resignFirstResponder()
    }

    // 带 ⌘ 的组合键走这里, 其余的走 keyDown
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        guard recording else { return super.performKeyEquivalent(with: event) }
        capture(event)
        return true
    }

    override func keyDown(with event: NSEvent) {
        guard recording else { return super.keyDown(with: event) }
        capture(event)
    }

    private func capture(_ e: NSEvent) {
        let flags = e.modifierFlags.intersection([.command, .option, .control, .shift])
        if flags.isEmpty, e.keyCode == 53 { return finish() } // Esc: 取消
        if flags.isEmpty, e.keyCode == 51 || e.keyCode == 117 { // Delete: 清除
            Config.setHotkey(which, keyCode: -1, modifiers: 0, display: "")
            return finish()
        }
        // 全局快捷键得带 ⌘ / ⌥ / ⌃: 光一个字母会把正常打字劫走
        guard !flags.intersection([.command, .option, .control]).isEmpty else { return }
        var name = ""
        if flags.contains(.control) { name += "⌃" }
        if flags.contains(.option) { name += "⌥" }
        if flags.contains(.shift) { name += "⇧" }
        if flags.contains(.command) { name += "⌘" }
        let key = (e.charactersIgnoringModifiers ?? "").uppercased()
        name += key == " " ? "Space" : key
        Config.setHotkey(which, keyCode: Int(e.keyCode), modifiers: HotKeys.carbonModifiers(flags), display: name)
        finish()
    }
}
