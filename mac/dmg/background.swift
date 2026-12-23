// dmg 窗口的背景图 (package.sh 用): 一行说明, 一个从 ObTrans 指向「应用程序」的箭头。
// 位置跟 settings.py 对应, 单位是点, 从左上角算。用法: swift background.swift <输出目录> → background.png、background@2x.png
// 抄自 ObEdit, 换了字和颜色。
import AppKit

let size = NSSize(width: 660, height: 460) // 比窗口高一点: 标题栏多高都不露边
func color(_ hex: UInt32) -> NSColor {
    NSColor(srgbRed: CGFloat(hex >> 16 & 255) / 255, green: CGFloat(hex >> 8 & 255) / 255, blue: CGFloat(hex & 255) / 255, alpha: 1)
}

for scale in [1, 2] {
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(size.width) * scale, pixelsHigh: Int(size.height) * scale, bitsPerSample: 8,
                               samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    rep.size = size
    let context = NSGraphicsContext(bitmapImageRep: rep)!
    NSGraphicsContext.current = NSGraphicsContext(cgContext: context.cgContext, flipped: true)
    context.cgContext.translateBy(x: 0, y: size.height)
    context.cgContext.scaleBy(x: 1, y: -1)
    NSGradient(starting: color(0xFFFFFF), ending: color(0xFFE6DC))!.draw(in: NSRect(origin: .zero, size: size), angle: 90)
    let words = NSAttributedString(string: "把 ObTrans 拖进「应用程序」就装好了",
                                   attributes: [.font: NSFont.systemFont(ofSize: 22, weight: .semibold), .foregroundColor: color(0x40231C)])
    words.draw(at: NSPoint(x: (size.width - words.size().width) / 2, y: 52))
    let arrow = NSBezierPath()
    arrow.move(to: NSPoint(x: 278, y: 205))
    arrow.line(to: NSPoint(x: 380, y: 205))
    arrow.move(to: NSPoint(x: 354, y: 179))
    arrow.line(to: NSPoint(x: 380, y: 205))
    arrow.line(to: NSPoint(x: 354, y: 231))
    arrow.lineWidth = 9
    arrow.lineCapStyle = .round
    arrow.lineJoinStyle = .round
    color(0xF4573C).setStroke()
    arrow.stroke()
    let name = scale == 1 ? "background.png" : "background@2x.png"
    try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: CommandLine.arguments[1]).appendingPathComponent(name))
}
