#!/bin/sh
# Builds Köprü.app into dist/. Pass "universal" for Intel + Apple Silicon.
set -eu
cd "$(dirname "$0")/.."
target="${CARGO_TARGET_DIR:-target}"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
app="dist/Köprü.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS"
if [ "${1:-}" = universal ]; then
    for arch in aarch64 x86_64; do cargo build --release --locked --target $arch-apple-darwin; done
    lipo -create -output "$app/Contents/MacOS/kopru" \
        "$target/aarch64-apple-darwin/release/kopru" "$target/x86_64-apple-darwin/release/kopru"
else
    cargo build --release --locked
    cp "$target/release/kopru" "$app/Contents/MacOS/kopru"
fi
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key><string>io.github.akcware.kopru</string>
    <key>CFBundleName</key><string>Köprü</string>
    <key>CFBundleExecutable</key><string>kopru</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>LSMinimumSystemVersion</key><string>13.0</string>
    <key>LSUIElement</key><true/>
</dict>
</plist>
PLIST
codesign --force --sign - "$app"
echo "$app"
