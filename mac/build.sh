#!/bin/sh
# 在 Mac 上打出 dist/ObTrans.app (Intel 和 Apple 芯片通用):
#   ./mac/build.sh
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

# 2. Swift 的界面, 链接上面的库。两种芯片分开编再合 (一条命令编两种要完整的 Xcode, 这样只要命令行工具)
for a in arm64 x86_64; do
    swift build -c release --arch "$a"
done

# 3. 装成 .app
APP=dist/ObTrans.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
lipo -create \
    "$(swift build -c release --arch arm64 --show-bin-path)/ObTrans" \
    "$(swift build -c release --arch x86_64 --show-bin-path)/ObTrans" \
    -output "$APP/Contents/MacOS/ObTrans"
cp Info.plist "$APP/Contents/Info.plist"
# 版本号只在根目录的 Cargo.toml 里写一处 ([workspace.package] version), 这里抄进去
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' ../Cargo.toml | head -n 1)
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" "$APP/Contents/Info.plist"

# 图标: 跟 Windows 版同一张图 (win/assets/make-icon.ps1 画的), 缩成各个尺寸
ICONSET="$(mktemp -d)/AppIcon.iconset"
mkdir -p "$ICONSET"
for s in 16 32 128 256 512; do
    sips -z "$s" "$s" ../win/assets/obtrans-icon.png --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
    d=$((s * 2))
    sips -z "$d" "$d" ../win/assets/obtrans-icon.png --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"

# 4. 本机签名 (没有开发者证书也能在自己电脑上跑; 要发给别人得换成正式证书并公证)
codesign --force --sign - "$APP"
echo "OK: $(pwd)/$APP"
