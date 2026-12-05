// swift-tools-version:5.9
// ObTrans 的 Mac 版: Swift/AppKit 写界面, 翻译逻辑链接 Rust 写的 obtrans-core (lib/libobtrans_core.a)。
// 不要直接 swift build —— 用 ./build.sh, 它先把 Rust 那边编好放到 lib/ 下, 最后打成 ObTrans.app。
import Foundation
import PackageDescription

// 绝对路径: 链接器不一定在这个目录下跑, 写 "-Llib" 会找不到
let libDir = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("lib").path

let package = Package(
    name: "ObTrans",
    platforms: [.macOS(.v13)],
    targets: [
        // 只是把 C 头文件带进 Swift
        .target(name: "CObTrans"),
        .executableTarget(
            name: "ObTrans",
            dependencies: ["CObTrans"],
            linkerSettings: [
                .unsafeFlags(["-L\(libDir)"]),
                .linkedLibrary("obtrans_core"),
                .linkedFramework("Carbon"),
            ]
        ),
    ]
)
