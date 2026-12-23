#!/bin/sh
# 在 Mac 上打出 dist/ObTrans.app (Intel 和 Apple 芯片通用):
#   ./mac/build.sh
# 发给别人的安装包 (dmg, 公证) 用 package.sh 打。
# 要装好 Rust (rustup) 和 Xcode 命令行工具 (swift、lipo、iconutil、codesign)。
set -eu
cd "$(dirname "$0")"

# 1. Rust 的翻译逻辑 → 两种芯片各编一份静态库, 合成一个
rustup target add aarch64-apple-darwin x86_64-apple-darwin
for t in aarch64-apple-darwin x86_64-apple-darwin; do
    cargo build --release -p obtrans-core --target "$t"
done
mkdir -p lib
lipo -create \
    ../target/aarch64-apple-darwin/release/libobtrans_core.a \
    ../target/x86_64-apple-darwin/release/libobtrans_core.a \
    -output lib/libobtrans_core.a

# 2. Swift 的界面, 链接上面的库。两种芯片分开编再合 (一条命令编两种要完整的 Xcode, 这样只要命令行工具)。
#    编完一种马上拷走: 新版 SwiftPM 两种芯片的产物放在同一个目录, 后编的会盖掉先编的
BIN="$(mktemp -d)"
for a in arm64 x86_64; do
    swift build -c release --arch "$a"
    cp "$(swift build -c release --arch "$a" --show-bin-path)/ObTrans" "$BIN/ObTrans-$a"
done

# 3. 装成 .app
APP=dist/ObTrans.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
lipo -create "$BIN/ObTrans-arm64" "$BIN/ObTrans-x86_64" -output "$APP/Contents/MacOS/ObTrans"
cp Info.plist "$APP/Contents/Info.plist"
# 版本号只在根目录的 Cargo.toml 里写一处 ([workspace.package] version), 这里抄进去
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' ../Cargo.toml | head -n 1)
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" "$APP/Contents/Info.plist"

# 图标: 设计给的成品 (Obroom 图标套装 S4-C1), 小尺寸是单独调过的, 不要从大图缩。
# 菜单栏图标是单色模板图 (18 / 36 px), 随系统深浅色染色
cp AppIcon.icns MenuIcon.png MenuIcon@2x.png "$APP/Contents/Resources/"
# 关于页「效率搭档」的图标
cp siblings/*.png "$APP/Contents/Resources/"

# 4. 签名: 钥匙串里有 Developer ID 证书就用它 (公证要求强化运行时和时间戳), 没有就本机签名, 只能在自己电脑上跑
SIGN_ID=$(security find-identity -v -p codesigning | sed -n 's/.*"\(Developer ID Application: .*\)"/\1/p' | head -n 1)
if [ -n "$SIGN_ID" ]; then
    codesign --force --options runtime --timestamp --sign "$SIGN_ID" "$APP"
else
    codesign --force --sign - "$APP"
fi
codesign --verify --strict "$APP"
echo "OK: $(pwd)/$APP (${SIGN_ID:-本机签名})"
