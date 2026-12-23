#!/bin/sh
# 打 Mac 的发布包 dist/obtrans-v版本号-macos.dmg: 编译签名 (build.sh) → dmg → 公证。平时开发用 build.sh 就够了。
#   NOTARY_PROFILE=<凭据名> ./mac/package.sh     凭据先用 xcrun notarytool store-credentials <凭据名> 存好
#   ./mac/package.sh                             不公证, 只看看打包的样子
set -eu
cd "$(dirname "$0")"
./build.sh

APP=dist/ObTrans.app
VERSION=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$APP/Contents/Info.plist")
DMG="dist/obtrans-v$VERSION-macos.dmg"

# 打开后的窗口: 布局在 dmg/settings.py, 背景图由 dmg/background.swift 画, dmgbuild 拼 (第一次用时装到 target 下)
TOOL=../target/dmgbuild
[ -x "$TOOL/bin/dmgbuild" ] || { python3 -m venv "$TOOL" && "$TOOL/bin/pip" install -q --disable-pip-version-check dmgbuild==1.6.5; }
PICTURE="$(mktemp -d)"
swift dmg/background.swift "$PICTURE"
rm -f "$DMG"
"$TOOL/bin/dmgbuild" -s dmg/settings.py -D app="$APP" -D background="$PICTURE/background.png" ObTrans "$DMG" >/dev/null

# dmg 本身也要签, 用签 .app 的那张证书
SIGN_ID=$(codesign -dvv "$APP" 2>&1 | sed -n 's/^Authority=\(Developer ID Application: .*\)/\1/p')
if [ -n "$SIGN_ID" ]; then
    codesign --force --timestamp --sign "$SIGN_ID" "$DMG"
fi
if [ -n "${NOTARY_PROFILE:-}" ]; then
    xcrun notarytool submit "$DMG" --keychain-profile "$NOTARY_PROFILE" --wait
    xcrun stapler staple "$DMG"
    spctl -a -t open --context context:primary-signature -v "$DMG"
else
    echo "注意: 没给 NOTARY_PROFILE, 没公证, 别人下载后打开会被系统拦下" >&2
fi
echo "OK: $(pwd)/$DMG"
