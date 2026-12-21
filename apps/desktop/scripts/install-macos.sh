#!/bin/sh
# Builds OpenCut.app (release binary, FFmpeg libraries, app icon) and
# installs it in /Applications, or in the folder given as the first argument.
set -eu

ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
DEST=${1:-/Applications}
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

cargo build --release -p opencut-desktop --manifest-path "$ROOT/Cargo.toml"
BINARY="$ROOT/target/release/opencut-desktop"

APP="$WORK/OpenCut.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" "$APP/Contents/Frameworks"
cp "$BINARY" "$APP/Contents/MacOS/OpenCut"

# FFmpeg: copy the libraries the binary loads through @rpath and point the
# rpath at the bundle instead of the build cache.
for rpath in $(otool -l "$BINARY" | awk '/LC_RPATH/ { getline; getline; print $2 }'); do
    for lib in $(otool -L "$BINARY" | awk '/@rpath\// { sub("@rpath/", "", $1); print $1 }'); do
        if [ -f "$rpath/$lib" ]; then
            cp -L "$rpath/$lib" "$APP/Contents/Frameworks/$lib"
        fi
    done
    install_name_tool -delete_rpath "$rpath" "$APP/Contents/MacOS/OpenCut"
done
install_name_tool -add_rpath "@executable_path/../Frameworks" "$APP/Contents/MacOS/OpenCut"

# Icon: the brand mark on macOS's icon grid (824px artwork in 1024px).
mkdir -p "$WORK/png" "$WORK/OpenCut.iconset"
swift "$ROOT/apps/desktop/scripts/render-icon.swift" "$ROOT/brand/marks/icon.svg" "$WORK/png"
for size in 16 32 128 256 512; do
    cp "$WORK/png/$size.png" "$WORK/OpenCut.iconset/icon_${size}x${size}.png"
    cp "$WORK/png/$((size * 2)).png" "$WORK/OpenCut.iconset/icon_${size}x${size}@2x.png"
done
iconutil -c icns "$WORK/OpenCut.iconset" -o "$APP/Contents/Resources/OpenCut.icns"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>OpenCut</string>
    <key>CFBundleDisplayName</key><string>OpenCut</string>
    <key>CFBundleIdentifier</key><string>app.opencut.desktop</string>
    <key>CFBundleExecutable</key><string>OpenCut</string>
    <key>CFBundleIconFile</key><string>OpenCut</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$VERSION</string>
    <key>CFBundleVersion</key><string>$VERSION</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.video</string>
    <key>LSMinimumSystemVersion</key><string>12.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
</dict>
</plist>
PLIST

# install_name_tool breaks the linker's signature; sign again (ad hoc).
codesign --force --deep --sign - "$APP"

rm -rf "$DEST/OpenCut.app"
cp -R "$APP" "$DEST/OpenCut.app"
# Make Finder and the Dock pick up the new icon.
touch "$DEST/OpenCut.app"
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$DEST/OpenCut.app" 2>/dev/null || true
echo "Installed $DEST/OpenCut.app"
