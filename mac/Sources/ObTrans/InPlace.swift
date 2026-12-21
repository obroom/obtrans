// 屏幕翻译 (同 Windows 版 inplace.rs): 冻结屏幕框选一块, 那一块上面钉一个置顶的小窗口, 先放原图, 一条光带上下扫着等结果;
// 译好后光带再扫一趟, 扫过的地方换成中文译文 (盖住原文, 画在原来的位置)。不管原文是什么语言, 一律译成中文。
//
// 之后它就像一张钉在屏幕上的图: 拖动 = 挪位置; 滚轮 = 缩放 (光标指着的那一点不动); 双击 / Esc = 关掉;
// ⌘C = 复制译文; 右键 = 菜单 (复制译文、复制原文、放进翻译窗口、关闭)。一次只留一张。
// 识别或翻译出错时不在这儿显示 (框可能小得放不下一句话): 关掉自己, 交给翻译窗口去说。

import AppKit

/// 强调色: 蓝 #2B7DE9 (同 Windows 版)
private let accent = NSColor(srgbRed: 0x2B / 255.0, green: 0x7D / 255.0, blue: 0xE9 / 255.0, alpha: 1)

// ───────────── 框选 ─────────────

/// 冻结每块屏幕 (拍下来铺满), 压暗, 拖框选一块; Esc / 右键取消。交互同系统截图
enum ScreenSelect {
    struct Picked {
        /// 框到的那一块 (像素)
        let image: CGImage
        /// 它在屏幕上的位置 (全局坐标, 点)
        let frame: NSRect
    }

    private static var windows: [NSWindow] = []
    private static var done: ((Result<Picked, TransError>?) -> Void)?

    /// 回调在主线程: nil = 取消了
    static func start(_ completion: @escaping (Result<Picked, TransError>?) -> Void) {
        guard windows.isEmpty else { return }
        // 没权限时拍到的只有桌面壁纸: 先问系统要, 要到了得重开程序才生效
        guard CGPreflightScreenCaptureAccess() else {
            CGRequestScreenCaptureAccess()
            return completion(.failure(TransError(message: "屏幕翻译要截屏权限：在「系统设置 → 隐私与安全性 → 录屏与系统录音」（macOS 14 及更早叫「屏幕录制」）里打开 ObTrans，再退出重开 ObTrans。")))
        }
        done = completion
        for screen in NSScreen.screens {
            guard let id = screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? CGDirectDisplayID,
                  let shot = CGDisplayCreateImage(id)
            else { continue }
            let w = KeyWindow(contentRect: screen.frame, styleMask: .borderless, backing: .buffered, defer: false)
            w.level = .screenSaver
            w.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
            w.isReleasedWhenClosed = false
            w.contentView = SelectView(shot: shot, screen: screen.frame)
            w.setFrame(screen.frame, display: false)
            w.orderFrontRegardless()
            windows.append(w)
        }
        guard let first = windows.first else {
            done = nil
            return completion(.failure(TransError(message: "截屏失败")))
        }
        NSApp.activate(ignoringOtherApps: true)
        // 光标在哪块屏幕上, 键盘焦点 (Esc) 就给哪块
        let mouse = NSEvent.mouseLocation
        let key = windows.first { $0.frame.contains(mouse) } ?? first
        key.makeKeyAndOrderFront(nil)
        key.makeFirstResponder(key.contentView)
    }

    fileprivate static func finish(_ r: Result<Picked, TransError>?) {
        for w in windows { w.orderOut(nil) }
        windows.removeAll()
        let d = done
        done = nil
        d?(r)
    }
}

/// 无边框的窗口默认拿不到键盘焦点 (收不到 Esc / ⌘C)
private final class KeyWindow: NSWindow {
    override var canBecomeKey: Bool { true }
}

private final class SelectView: NSView {
    private let shot: CGImage
    /// 这块屏幕的位置 (全局坐标, 点)
    private let screen: NSRect
    private var from: NSPoint?
    private var to: NSPoint?

    init(shot: CGImage, screen: NSRect) {
        self.shot = shot
        self.screen = screen
        super.init(frame: NSRect(origin: .zero, size: screen.size))
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    override var acceptsFirstResponder: Bool { true }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    override func resetCursorRects() { addCursorRect(bounds, cursor: .crosshair) }

    private var selection: NSRect? {
        guard let a = from, let b = to else { return nil }
        return NSRect(x: min(a.x, b.x), y: min(a.y, b.y), width: abs(a.x - b.x), height: abs(a.y - b.y)).intersection(bounds)
    }

    override func draw(_ dirtyRect: NSRect) {
        guard let ctx = NSGraphicsContext.current?.cgContext else { return }
        ctx.draw(shot, in: bounds)
        // 压暗, 框里的那块亮着
        ctx.setFillColor(NSColor.black.withAlphaComponent(0.45).cgColor)
        if let sel = selection {
            ctx.addRect(bounds)
            ctx.addRect(sel)
            ctx.fillPath(using: .evenOdd)
            // 橙色边框, 亮底暗底上都看得清 (同 Windows 版)
            ctx.setStrokeColor(NSColor.orange.cgColor)
            ctx.stroke(sel.insetBy(dx: -0.5, dy: -0.5), width: 1)
        } else {
            ctx.fill(bounds)
        }
    }

    override func mouseDown(with event: NSEvent) {
        from = convert(event.locationInWindow, from: nil)
        to = from
        needsDisplay = true
    }

    override func mouseDragged(with event: NSEvent) {
        to = convert(event.locationInWindow, from: nil)
        needsDisplay = true
    }

    override func mouseUp(with event: NSEvent) {
        to = convert(event.locationInWindow, from: nil)
        // 宽或高不到 8 点算误触, 取消
        guard let sel = selection, sel.width >= 8, sel.height >= 8 else { return ScreenSelect.finish(nil) }
        // shortcut: 框只能在一块屏幕里, 跨屏框要把几块屏幕的图拼起来 (各屏缩放可能不同), 有人要再做
        let s = CGFloat(shot.width) / bounds.width
        let px = CGRect(x: sel.minX * s, y: (bounds.height - sel.maxY) * s, width: sel.width * s, height: sel.height * s).integral
        guard let crop = shot.cropping(to: px) else { return ScreenSelect.finish(.failure(TransError(message: "截屏失败"))) }
        // 裁的时候取了整, 屏幕上的位置按取整后的像素算, 盖上去才对得齐
        let frame = NSRect(x: screen.minX + px.minX / s, y: screen.minY + bounds.height - px.maxY / s, width: px.width / s, height: px.height / s)
        ScreenSelect.finish(.success(ScreenSelect.Picked(image: crop, frame: frame)))
    }

    override func rightMouseDown(with event: NSEvent) { ScreenSelect.finish(nil) }

    override func keyDown(with event: NSEvent) {
        if event.keyCode == 53 { ScreenSelect.finish(nil) } // Esc
    }
}

// ───────────── 识别 + 翻译 ─────────────

/// 一段原文和它的译文
private struct Piece {
    let block: Block
    let text: String
}

private struct Done {
    let pieces: [Piece]
    let source: String
    let translated: String
}

/// 认出的各行 → 按位置分段 → 一次翻成中文 → 译文按行对回各段 (在后台)
private func recognizeAndTranslate(_ image: CGImage, _ engine: Engine) async -> Result<Done, TransError> {
    let lines: [OcrLine]
    switch OCR.lines(image) {
    case .success(let l): lines = l
    case .failure(let e): return .failure(e)
    }
    let all = Core.blocks(lines)
    let source = all.map(\.text).joined(separator: "\n")
    // 已经是中文的段不翻也不动
    let todo = all.indices.filter { !isChinese(all[$0].text) }
    if todo.isEmpty {
        return .failure(TransError(message: "框到的文字已经是中文了。屏幕翻译只译成中文，要译成英文请用截图翻译"))
    }
    let text = todo.map { all[$0].text }.joined(separator: "\n")
    let translated: String
    switch await Core.translateLines(engine, text) {
    case .success(let t): translated = t.text
    case .failure(let e): return .failure(e)
    }
    let out = translated.components(separatedBy: .newlines).map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
    if out.count == todo.count {
        // 「复制译文」给的是整块的: 没翻的段 (本来就是中文的) 原样留在原来的位置上
        var whole = all.map(\.text)
        for (i, t) in zip(todo, out) { whole[i] = t }
        let pieces = zip(todo, out).map { Piece(block: all[$0], text: $1) }
        return .success(Done(pieces: pieces, source: source, translated: whole.joined(separator: "\n")))
    }
    // 行数对不上 (AI 把几行并成了一行之类): 没法按段摆, 整块当一段
    let bs = todo.map { all[$0] }
    let x = bs.map(\.x).min() ?? 0, y = bs.map(\.y).min() ?? 0
    let r = bs.map { $0.x + $0.w }.max() ?? 0, b = bs.map { $0.y + $0.h }.max() ?? 0
    let lineH = bs.map(\.line_h).reduce(0, +) / Double(bs.count)
    let joined = out.joined(separator: "\n")
    return .success(Done(pieces: [Piece(block: Block(text: text, x: x, y: y, w: r - x, h: b - y, line_h: lineH, lines: 2), text: joined)], source: source, translated: joined))
}

/// 这一段是不是已经是中文 (有汉字、汉字不比英文单词少, 而且没有假名和谚文: 日文里也全是汉字)
private func isChinese(_ text: String) -> Bool {
    Core.detect(text) == .zh && !text.unicodeScalars.contains { (0x3040 ... 0x30FF).contains($0.value) || (0xAC00 ... 0xD7AF).contains($0.value) }
}

// ───────────── 把译文画到原文的位置 ─────────────

/// 整数矩形, 左上角原点 (像素)
private struct IRect {
    var l, t, r, b: Int
}

/// 读写像素用: RGBA, 自顶向下
private struct Pixels {
    let p: [UInt8]
    let w: Int
    let h: Int

    func rgb(_ x: Int, _ y: Int) -> (Int, Int, Int) {
        let i = (y * w + x) * 4
        return (Int(p[i]), Int(p[i + 1]), Int(p[i + 2]))
    }

    func dist(_ x: Int, _ y: Int, _ bg: (Int, Int, Int)) -> Int {
        let c = rgb(x, y)
        return abs(c.0 - bg.0) + abs(c.1 - bg.1) + abs(c.2 - bg.2)
    }

    /// (x, y) 这个像素是不是明显不是底色 (别的字、图标、边框、另一块底色)
    func differs(_ bg: (Int, Int, Int), _ x: Int, _ y: Int) -> Bool { dist(x, y, bg) > 60 }
}

/// a ..< b, a > b 时是空的 (Swift 的 a..<b 那样会崩)
private func span(_ a: Int, _ b: Int) -> StrideTo<Int> { stride(from: a, to: b, by: 1) }

/// 一段译文怎么摆
private struct Layout {
    let text: String
    /// 用底色盖掉的那一块 (原文 + 译文占的地方)
    let cover: IRect
    /// 译文画在哪 (宽 = 折行的宽度)
    let at: IRect
    let px: Int
    let bg: (Int, Int, Int)
    let fg: (Int, Int, Int)
}

private func font(_ px: Int) -> NSFont { .systemFont(ofSize: CGFloat(px)) }

/// 原图上把每段原文盖掉、画上译文, 得到一张新图
private func compose(_ base: CGImage, _ pieces: [Piece]) -> CGImage? {
    let (w, h) = (base.width, base.height)
    let srgb = CGColorSpace(name: CGColorSpace.sRGB)!
    // 用原图的色彩空间: 揭开译文时没盖到的地方颜色不能跳
    let cs = base.colorSpace.flatMap { $0.model == .rgb ? $0 : nil } ?? srgb
    guard let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4, space: cs, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        ?? CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4, space: srgb, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue),
        let data = ctx.data
    else { return nil }
    ctx.draw(base, in: CGRect(x: 0, y: 0, width: w, height: h))
    let pix = Pixels(p: Array(UnsafeBufferPointer(start: data.assumingMemoryBound(to: UInt8.self), count: w * h * 4)), w: w, h: h)
    // 译文和原文一样的段不动 (数字、代码、本来就是目标语言的)
    let layouts = pieces.filter { $0.text.trimmingCharacters(in: .whitespaces) != $0.block.text.trimmingCharacters(in: .whitespaces) }.map { layout(pix, $0) }

    // 下面按左上角原点画
    ctx.translateBy(x: 0, y: CGFloat(h))
    ctx.scaleBy(x: 1, y: -1)
    let color = { (c: (Int, Int, Int)) in CGColor(colorSpace: ctx.colorSpace ?? srgb, components: [CGFloat(c.0) / 255, CGFloat(c.1) / 255, CGFloat(c.2) / 255, 1]) ?? .black }
    // 先全盖完再写字: 挨得近的两段, 后一段的底色不会盖掉前一段的字
    for l in layouts {
        ctx.setFillColor(color(l.bg))
        ctx.fill(CGRect(x: l.cover.l, y: l.cover.t, width: l.cover.r - l.cover.l, height: l.cover.b - l.cover.t))
    }
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(cgContext: ctx, flipped: true)
    for l in layouts {
        let s = NSAttributedString(string: l.text, attributes: [.font: font(l.px), .foregroundColor: NSColor(cgColor: color(l.fg)) ?? .black])
        s.draw(with: NSRect(x: l.at.l, y: l.at.t, width: l.at.r - l.at.l + 1, height: l.at.b - l.at.t), options: [.usesLineFragmentOrigin, .usesFontLeading])
    }
    NSGraphicsContext.restoreGraphicsState()
    return ctx.makeImage()
}

/// 一段译文摆在哪、多大的字、什么颜色。
///
/// 字号从原文的行高起。译文比原文长、放不下时, 先看旁边有没有空地: 单行的 (按钮、标题) 往右占, 都可以往下占,
/// 占到碰见别的东西为止 (看像素: 和底色不一样的就是别的字、图标、边框); 没有空地才一号一号缩字, 最小缩到六成
private func layout(_ pix: Pixels, _ piece: Piece) -> Layout {
    let b = piece.block
    let (iw, ih) = (pix.w, pix.h)
    let bx = min(max(Int(b.x), 0), iw - 1), by = min(max(Int(b.y), 0), ih - 1)
    let br = min(max(Int((b.x + b.w).rounded(.up)), bx + 1), iw), bb = min(max(Int((b.y + b.h).rounded(.up)), by + 1), ih)
    let lh = max(b.line_h, 6)
    let pad = max(Int(lh * 0.2), 2)
    // 盖原文时往行框外多盖的一丁点 (g、y 的尾巴有时伸出框一两个像素); 不能多: 扩出去会盖到这块底色外面的东西
    let m = max(Int((lh * 0.08).rounded()), 1)
    let box = IRect(l: bx, t: by, r: br, b: bb)
    let bg = background(pix, box)
    let fg = foreground(pix, box, bg)

    let right = clearTo(pix, bg, IRect(l: bx, t: by, r: min(br + m, iw), b: bb), down: false) - pad
    let maxW = b.lines == 1 ? max(right - bx, br - bx) : br - bx
    let bottom = clearTo(pix, bg, IRect(l: bx, t: by, r: min(bx + maxW, iw), b: min(bb + m, ih)), down: true) - m

    let measure = { (px: Int) -> (Int, Int, Int) in
        let f = font(px)
        let r = NSAttributedString(string: piece.text, attributes: [.font: f]).boundingRect(with: NSSize(width: CGFloat(maxW), height: 1e6), options: [.usesLineFragmentOrigin, .usesFontLeading])
        return (Int(r.width.rounded(.up)), Int(r.height.rounded(.up)), Int(NSLayoutManager().defaultLineHeight(for: f).rounded(.up)))
    }
    let start = max(Int((lh / boxPerEm(b.text)).rounded()), 8)
    let minPx = min(max(start * 6 / 10, 9), start)
    var px = start
    // (宽, 高, 一行的高, 是不是原文的框里就放得下)
    var (tw, th, line, inside) = (0, 0, 0, false)
    while true {
        (tw, th, line) = measure(px)
        // 字体自带的行间空白 (行高比字号多出来的那截) 不算超
        inside = th <= (bb - by) + max(line - px, 0) + pad
        if inside || th <= bottom - by || px <= minPx { break }
        px -= 1
    }
    // 框里放得下: 对着原文的中线摆。放不下: 从原文的顶上起往下排, 最多排到下面那个东西跟前
    let top = inside ? max((by + bb - th) / 2, 0) : max(by - (line - px) / 2, 0)
    let at = IRect(l: bx, t: top, r: bx + min(max(tw, 1), max(maxW, 1)), b: min(top + th, max(bottom, bb)))
    // 盖掉原文的行框; 译文真的比它宽 / 多出了行才跟着往右、往下加 (译文那一块最下面是字体自带的行间空白, 没有笔画, 不算)
    let cr = max(br, at.r), cb = max(bb, at.b - max(line - px, 0))
    // 一条线上是不是大半都不是底色 (那就是到了这块底色的边, 不是零星的笔画)
    let foreign = { (r: IRect) -> Bool in
        let (x0, x1, y0, y1) = (max(r.l, 0), min(r.r, iw), max(r.t, 0), min(r.b, ih))
        let n = max(x1 - x0, 0) * max(y1 - y0, 0)
        guard n > 0 else { return false }
        let xs = span(x0, x1), ys = span(y0, y1)
        return ys.reduce(0) { acc, y in acc + xs.filter { pix.differs(bg, $0, y) }.count } * 2 > n
    }
    // 每一边往外挪多少。at(k) = 这一边往里数第 k 条线 (-1 = 紧挨着的外面那条)。字贴着色块的边时行框会伸出去一点:
    // 伸出去了就往里收 (最多收三成行高); 外面紧挨着别的颜色就不动; 都不是才往外多盖 m (盖住伸出框的笔画尾巴)
    let settle = { (at: (Int) -> IRect) -> Int in
        let inset = span(0, Int(lh * 0.3)).prefix(while: { foreign(at($0)) }).count
        if inset > 0 { return -inset }
        return foreign(at(-1)) ? 0 : m
    }
    let cover = IRect(
        l: max(bx - settle { IRect(l: bx + $0, t: by, r: bx + $0 + 1, b: bb) }, 0),
        t: max(by - settle { IRect(l: bx, t: by + $0, r: br, b: by + $0 + 1) }, 0),
        r: min(cr + settle { IRect(l: cr - 1 - $0, t: by, r: cr - $0, b: bb) }, iw),
        b: min(cb + settle { IRect(l: bx, t: cb - 1 - $0, r: br, b: cb - $0) }, ih)
    )
    return Layout(text: piece.text, cover: cover, at: at, px: px, bg: bg, fg: fg)
}

/// 从 r 的右边 (down = 下边) 往外找, 第一条上面有别的东西的列 / 行在哪; 一路干净就是图的边
private func clearTo(_ pix: Pixels, _ bg: (Int, Int, Int), _ r: IRect, down: Bool) -> Int {
    if down {
        return span(r.b, pix.h).first { y in span(r.l, r.r).contains { pix.differs(bg, $0, y) } } ?? pix.h
    }
    return span(r.r, pix.w).first { x in span(r.t, r.b).contains { pix.differs(bg, x, $0) } } ?? pix.w
}

/// OCR 给的行框高度是字号 (em) 的多少倍, 用来从行高倒推原文的字号。
/// 实测 (Vision, 26 ~ 28 像素的字): 一般的行是 0.96 ~ 1.0 倍 (比 Windows 的 OneOCR 紧, 那边是 1.18);
/// 只有没有往下出头的字母 (g j p q y…) 的英文短词矮一截, 0.85 ~ 0.92 倍 —— "Save" 的框就比旁边 "Open settings" 的矮
private func boxPerEm(_ source: String) -> Double {
    let deep = source.contains { "gjpqy,;()[]{}|_".contains($0) }
    return source.allSatisfy(\.isASCII) && source.count < 12 && !deep ? 0.9 : 1.0
}

/// 一段的底色: 它外框那一圈上最多的颜色 (字在框里面, 圈上基本都是背景)
private func background(_ pix: Pixels, _ r: IRect) -> (Int, Int, Int) {
    // 颜色粗分成 32 级再数, 抗锯齿和轻微的渐变算同一种; 值 = (个数, 各通道的和)
    var seen: [Int: (n: Int, r: Int, g: Int, b: Int)] = [:]
    func add(_ x: Int, _ y: Int) {
        let c = pix.rgb(x, y)
        let k = (c.0 >> 3) << 10 | (c.1 >> 3) << 5 | c.2 >> 3
        let e = seen[k] ?? (0, 0, 0, 0)
        seen[k] = (e.n + 1, e.r + c.0, e.g + c.1, e.b + c.2)
    }
    for x in span(r.l, r.r) {
        add(x, r.t)
        add(x, r.b - 1)
    }
    for y in span(r.t, r.b) {
        add(r.l, y)
        add(r.r - 1, y)
    }
    guard let e = seen.values.max(by: { $0.n < $1.n }) else { return (255, 255, 255) }
    return (e.r / e.n, e.g / e.n, e.b / e.n)
}

/// 一段的字色: 框里和底色差得最远的那批像素 (笔画的芯) 的平均色; 没什么反差 (认错了 / 字很淡) 就用黑或白
private func foreground(_ pix: Pixels, _ r: IRect, _ bg: (Int, Int, Int)) -> (Int, Int, Int) {
    // 大段文字不用每个像素都看: 抽着看, 最多两万个左右
    let step = max(Int((Double((r.r - r.l) * (r.b - r.t)) / 20000).squareRoot().rounded(.up)), 1)
    var samples: [(Int, Int)] = []
    for y in stride(from: r.t, to: r.b, by: step) {
        for x in stride(from: r.l, to: r.r, by: step) { samples.append((x, y)) }
    }
    let far = samples.map { pix.dist($0.0, $0.1, bg) }.max() ?? 0
    if far < 90 {
        let lum = (0.2126 * Double(bg.0) + 0.7152 * Double(bg.1) + 0.0722 * Double(bg.2)) / 255
        return lum > 0.5 ? (0x20, 0x20, 0x20) : (0xF0, 0xF0, 0xF0)
    }
    var (n, sr, sg, sb) = (0, 0, 0, 0)
    for (x, y) in samples where pix.dist(x, y, bg) * 5 >= far * 4 {
        let c = pix.rgb(x, y)
        (n, sr, sg, sb) = (n + 1, sr + c.0, sg + c.1, sb + c.2)
    }
    n = max(n, 1)
    return (sr / n, sg / n, sb / n)
}

// ───────────── 钉在屏幕上的窗口 ─────────────

final class InPlace {
    /// 一次只留一张
    private static var current: InPlace?

    private let window: KeyWindow
    private let view: PinView
    /// 原图的大小 (点)
    private let size: NSSize
    private var zoom: CGFloat = 1
    private let failed: (String) -> Void
    private let openText: (String) -> Void

    /// 四周的边框 (强调色), 让人看得出这是盖在上面的一层
    fileprivate static let border: CGFloat = 2

    /// 在屏幕上框到的位置盖一个窗口, 先放原图, 后台认字、翻译, 好了换成译文。
    /// failed = 出错了 (这时窗口已经关了); openText = 右键「放进翻译窗口」
    static func show(_ picked: ScreenSelect.Picked, failed: @escaping (String) -> Void, openText: @escaping (String) -> Void) {
        close()
        let p = InPlace(picked, failed: failed, openText: openText)
        current = p
        let engine = Config.engine(Config.engineID)
        let image = picked.image
        Task.detached(priority: .userInitiated) {
            let r = await recognizeAndTranslate(image, engine)
            let composed = (try? r.get()).flatMap { compose(image, $0.pieces) }
            await MainActor.run {
                guard current === p else { return } // 已经关了, 或者又开了一张
                switch r {
                case .success(let d): p.view.reveal(composed, source: d.source, translated: d.translated)
                case .failure(let e):
                    close()
                    failed(e.message)
                }
            }
        }
    }

    /// 关掉屏幕上的译文。返回原来是不是开着 (开着的话调用方要等它从屏幕上消失再截屏)
    @discardableResult
    static func close() -> Bool {
        guard let c = current else { return false }
        current = nil
        c.view.stop()
        c.window.orderOut(nil)
        return true
    }

    private init(_ picked: ScreenSelect.Picked, failed: @escaping (String) -> Void, openText: @escaping (String) -> Void) {
        self.failed = failed
        self.openText = openText
        size = picked.frame.size
        let b = Self.border
        window = KeyWindow(contentRect: picked.frame.insetBy(dx: -b, dy: -b), styleMask: .borderless, backing: .buffered, defer: false)
        view = PinView(base: picked.image)
        window.isReleasedWhenClosed = false
        window.level = .floating
        window.collectionBehavior = [.fullScreenAuxiliary]
        window.hasShadow = true
        // 不要淡入: 要像屏幕上那一块原地变了
        window.animationBehavior = .none
        window.contentView = view
        view.owner = self
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
        window.makeFirstResponder(view)
    }

    /// 滚轮一格缩放 10%, 光标指着的那一点不动
    fileprivate func zoom(by notches: CGFloat) {
        let new = min(max(zoom * pow(1.1, notches), 0.2), 5)
        guard abs(new - zoom) > 1e-4 else { return }
        zoom = new
        let old = window.frame
        let cursor = NSEvent.mouseLocation
        let b = Self.border
        let (nw, nh) = ((size.width * new).rounded() + b * 2, (size.height * new).rounded() + b * 2)
        let fx = min(max((cursor.x - old.minX) / old.width, 0), 1), fy = min(max((cursor.y - old.minY) / old.height, 0), 1)
        window.setFrame(NSRect(x: cursor.x - fx * nw, y: cursor.y - fy * nh, width: nw, height: nh), display: true)
    }

    fileprivate func copyTranslation() {
        guard !view.translated.isEmpty else { return }
        Self.copy(view.translated)
        view.flashCopied()
    }

    fileprivate static func copy(_ s: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(s, forType: .string)
    }

    fileprivate func sendToWindow() {
        let s = view.source
        Self.close()
        openText(s)
    }
}

private final class PinView: NSView {
    weak var owner: InPlace?
    private let base: CGImage
    private var done: CGImage?
    private(set) var source = ""
    private(set) var translated = ""

    private enum Phase { case scanning, revealing, shown }
    private var phase = Phase.scanning
    /// 这一阶段是什么时候开始的
    private var since = Date()
    private var timer: Timer?
    /// 刚复制过: 中间亮一下「已复制」
    private var copied = false
    /// 第几次复制: 连按几下以最后一下为准重新计时
    private var copyTick = 0

    /// 等结果时光带从上扫到下一趟要多久
    private static let sweep: TimeInterval = 2.2
    /// 结果出来后揭开译文的那一趟
    private static let revealTime: TimeInterval = 0.9

    init(base: CGImage) {
        self.base = base
        super.init(frame: .zero)
        let t = Timer(timeInterval: 1.0 / 60, repeats: true) { [weak self] _ in self?.needsDisplay = true }
        RunLoop.main.add(t, forMode: .common) // common: 拖着窗口走的时候光带也接着扫
        timer = t
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    func stop() {
        timer?.invalidate()
        timer = nil
    }

    func reveal(_ image: CGImage?, source: String, translated: String) {
        done = image
        self.source = source
        self.translated = translated
        (phase, since) = (.revealing, Date())
    }

    func flashCopied() {
        copied = true
        copyTick += 1
        let tick = copyTick
        needsDisplay = true
        DispatchQueue.main.asyncAfter(deadline: .now() + copiedFor) { [weak self] in
            guard let self, self.copyTick == tick else { return }
            self.copied = false
            self.needsDisplay = true
        }
    }

    override var acceptsFirstResponder: Bool { true }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    /// 0..1 → 0..1, 两头慢中间快
    private static func ease(_ t: Double) -> Double { t * t * (3 - 2 * t) }

    override func draw(_ dirtyRect: NSRect) {
        guard let ctx = NSGraphicsContext.current?.cgContext else { return }
        let b = InPlace.border
        let rect = bounds.insetBy(dx: b, dy: b)
        let t = Date().timeIntervalSince(since)
        // 光带的底边扫到了哪 (0 = 顶, 1 = 底, 按原图高 + 光带高算); nil = 不画光带
        let bandH = min(max(rect.height / 3, 24), 120)
        let travel = (rect.height + bandH) / rect.height
        var line: Double?
        switch phase {
        case .scanning: line = Self.ease(t.truncatingRemainder(dividingBy: Self.sweep) / Self.sweep) * travel
        case .revealing where t < Self.revealTime: line = Self.ease(t / Self.revealTime) * travel
        case .revealing:
            phase = .shown
            stop()
        case .shown: break
        }
        ctx.interpolationQuality = .high
        // 原图 → 译文 (光带扫过的那一截, 扫完了就是全部) → 光带
        ctx.draw(base, in: rect)
        if let done, phase != .scanning {
            let shownH = rect.height * min(line ?? 1, 1)
            ctx.saveGState()
            ctx.clip(to: NSRect(x: rect.minX, y: rect.maxY - shownH, width: rect.width, height: shownH))
            ctx.draw(done, in: rect)
            ctx.restoreGState()
        }
        if let line {
            // 上面透明, 越往下越亮, 最底下一条实线 (往下扫时像拖着一截尾巴)
            let y = rect.maxY - rect.height * line
            ctx.saveGState()
            ctx.clip(to: rect)
            NSGradient(colors: [accent.withAlphaComponent(0), accent.withAlphaComponent(0.08), accent.withAlphaComponent(0.4)], atLocations: [0, 0.5, 1], colorSpace: .sRGB)?
                .draw(in: NSRect(x: rect.minX, y: y, width: rect.width, height: bandH), angle: -90)
            accent.withAlphaComponent(0.95).setFill()
            NSRect(x: rect.minX, y: y, width: rect.width, height: 2).fill()
            ctx.restoreGState()
        }
        accent.setStroke()
        let edge = NSBezierPath(rect: bounds.insetBy(dx: b / 2, dy: b / 2))
        edge.lineWidth = b
        edge.stroke()
        if copied { toast("已复制译文") }
    }

    /// 窗口正中一个深色的小条, 上面一句白字
    private func toast(_ text: String) {
        let s = NSAttributedString(string: text, attributes: [.font: NSFont.systemFont(ofSize: 13), .foregroundColor: NSColor.white])
        let size = s.size()
        let pill = NSRect(x: bounds.midX - size.width / 2 - 12, y: bounds.midY - size.height / 2 - 6, width: size.width + 24, height: size.height + 12)
        NSColor(white: 0.19, alpha: 1).setFill()
        NSBezierPath(roundedRect: pill, xRadius: 6, yRadius: 6).fill()
        s.draw(at: NSPoint(x: pill.minX + 12, y: pill.minY + 6))
    }

    // 拖动 = 挪位置, 双击 = 关
    override func mouseDown(with event: NSEvent) {
        if event.clickCount == 2 {
            InPlace.close()
            return
        }
        window?.performDrag(with: event)
    }

    override func scrollWheel(with event: NSEvent) {
        // 触控板是一点一点来的, 滚轮一格是 1
        let d = event.hasPreciseScrollingDeltas ? event.scrollingDeltaY / 10 : event.scrollingDeltaY
        owner?.zoom(by: d)
    }

    override func keyDown(with event: NSEvent) {
        if event.keyCode == 53 { InPlace.close() } else { super.keyDown(with: event) } // Esc
    }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if event.modifierFlags.intersection(.deviceIndependentFlagsMask) == .command, event.charactersIgnoringModifiers == "c" {
            owner?.copyTranslation()
            return true
        }
        return super.performKeyEquivalent(with: event)
    }

    override func menu(for event: NSEvent) -> NSMenu? {
        let ready = done != nil || !translated.isEmpty
        let m = NSMenu()
        m.autoenablesItems = false
        func add(_ title: String, _ action: Selector, _ enabled: Bool) {
            let i = m.addItem(withTitle: title, action: action, keyEquivalent: "")
            i.target = self
            i.isEnabled = enabled
        }
        add("复制译文", #selector(copyTranslation), ready)
        add("复制原文", #selector(copySource), ready)
        add("放进翻译窗口", #selector(sendToWindow), ready)
        m.addItem(.separator())
        add("关闭", #selector(closeIt), true)
        return m
    }

    @objc private func copyTranslation() { owner?.copyTranslation() }
    @objc private func copySource() { InPlace.copy(source) }
    @objc private func sendToWindow() { owner?.sendToWindow() }
    @objc private func closeIt() { InPlace.close() }
}
