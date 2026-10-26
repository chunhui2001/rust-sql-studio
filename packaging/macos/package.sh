#!/bin/sh
# Build a macOS app bundle, a drag-to-Applications disk image, and a
# .pkg installer that copies the app into /Applications.
set -eu

# Drop AppleDouble sidecars from a component pkg and record the payload
# as root:admin, which is what /Applications expects.
strip_pkg_sidecars() {
    pkg=$1
    work=$(mktemp -d)
    files="$work/files"
    expanded="$work/expanded"
    pkgutil --expand "$pkg" "$expanded"
    mkdir -p "$files"
    (cd "$files" && gzip -dc "$expanded/Payload" | cpio -id)
    find "$files" -name '._*' -delete
    find "$files" -name '.DS_Store' -delete
    count=$(find "$files" | wc -l | tr -d ' ')
    kbytes=$(du -sk "$files" | awk '{print $1}')
    (cd "$files" && find . | cpio -o -H odc | gzip -c > "$expanded/Payload")
    mkbom "$files" "$work/bom-user"
    python3 - "$work/bom-user" "$work/bom.txt" <<'PY'
import subprocess, sys
src, dest = sys.argv[1:]
text = subprocess.check_output(["lsbom", src], text=True)
lines = []
for line in text.splitlines():
    parts = line.split("\t")
    if len(parts) < 3:
        raise SystemExit(f"unexpected bom line: {line!r}")
    parts[2] = "0/0"
    lines.append("\t".join(parts))
open(dest, "w").write("\n".join(lines) + "\n")
PY
    mkbom -i "$work/bom.txt" "$expanded/Bom"
    sed -i '' \
        -e "s/numberOfFiles=\"[0-9]*\"/numberOfFiles=\"$count\"/" \
        -e "s/installKBytes=\"[0-9]*\"/installKBytes=\"$kbytes\"/" \
        "$expanded/PackageInfo"
    pkgutil --flatten "$expanded" "$pkg"
    rm -rf "$work"
}

if [ "$(uname -s)" != "Darwin" ]; then
    echo "This packager only runs on macOS." >&2
    exit 1
fi

root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)
arch=$(uname -m)
app_name="Rust SQL Studio"
bundle_id="app.rust-sql-studio"
dist="$root/dist"
stage="$dist/dmg-stage"
app="$stage/$app_name.app"
dmg="$dist/Rust-SQL-Studio-$version-macos-$arch.dmg"
pkg="$dist/Rust-SQL-Studio-$version-macos-$arch.pkg"

echo "Building release binary..."
# A .app links AppKit dynamically; do not pass +crt-static.
(cd "$root" && cargo build --release --manifest-path "$root/Cargo.toml")

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"

cp "$root/target/release/rust-sql-studio" "$app/Contents/MacOS/rust-sql-studio"
chmod 755 "$app/Contents/MacOS/rust-sql-studio"

sed -e "s/__VERSION__/$version/g" -e "s/__BUNDLE_ID__/$bundle_id/g" \
    "$root/packaging/macos/Info.plist" > "$app/Contents/Info.plist"
printf 'APPL????' > "$app/Contents/PkgInfo"

iconset="$dist/AppIcon.iconset"
rm -rf "$iconset"
mkdir -p "$iconset"
python3 "$root/packaging/macos/render_app_icon.py" "$iconset/icon_512x512@2x.png"
# iconutil wants every standard size. The master is 1024px.
sips -z 512 512 "$iconset/icon_512x512@2x.png" --out "$iconset/icon_512x512.png" >/dev/null
cp "$iconset/icon_512x512.png" "$iconset/icon_256x256@2x.png"
sips -z 256 256 "$iconset/icon_512x512@2x.png" --out "$iconset/icon_256x256.png" >/dev/null
cp "$iconset/icon_256x256.png" "$iconset/icon_128x128@2x.png"
sips -z 128 128 "$iconset/icon_512x512@2x.png" --out "$iconset/icon_128x128.png" >/dev/null
cp "$iconset/icon_128x128.png" "$iconset/icon_32x32@2x.png"
sips -z 32 32 "$iconset/icon_512x512@2x.png" --out "$iconset/icon_32x32.png" >/dev/null
cp "$iconset/icon_32x32.png" "$iconset/icon_16x16@2x.png"
sips -z 16 16 "$iconset/icon_512x512@2x.png" --out "$iconset/icon_16x16.png" >/dev/null
iconutil -c icns "$iconset" -o "$app/Contents/Resources/AppIcon.icns"
rm -rf "$iconset"

# Ad-hoc signature so the bundle is a valid app on this Mac.
# Other Macs still need a Developer ID signature and notarization.
codesign --force --sign - "$app/Contents/MacOS/rust-sql-studio"
codesign --force --sign - "$app"

rm -f "$stage/Applications"
ln -s /Applications "$stage/Applications"

rm -f "$dmg"
hdiutil create -volname "$app_name" -srcfolder "$stage" -ov -format UDZO "$dmg" >/dev/null

rm -rf "$dist/$app_name.app"
cp -R "$app" "$dist/$app_name.app"

rm -f "$pkg"
COPYFILE_DISABLE=1 pkgbuild \
    --component "$dist/$app_name.app" \
    --install-location /Applications \
    --identifier "$bundle_id" \
    --version "$version" \
    "$pkg"
# pkgbuild records resource-fork sidecars (._*) when it cannot copy
# xattrs. Those extra files inside the bundle fail code signature checks
# after installation, so rebuild the payload without them and owned by root.
strip_pkg_sidecars "$pkg"

echo "App:  $dist/$app_name.app"
echo "Disk: $dmg"
echo "Pkg:  $pkg"
