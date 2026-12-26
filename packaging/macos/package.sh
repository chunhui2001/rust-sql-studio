#!/bin/sh
# Build macOS app bundles, drag-to-Applications disk images, and .pkg
# installers for Apple Silicon (arm64) and Intel (x86_64), under dist/.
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

ensure_targets() {
    if ! command -v rustup >/dev/null 2>&1; then
        echo "rustup is required to add aarch64-apple-darwin and x86_64-apple-darwin." >&2
        exit 1
    fi
    rustup target add aarch64-apple-darwin x86_64-apple-darwin
}

# Shared icns used by both architecture bundles.
build_icns() {
    iconset="$dist/AppIcon.iconset"
    icns="$dist/AppIcon.icns"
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
    iconutil -c icns "$iconset" -o "$icns"
    rm -rf "$iconset"
}

package_arch() {
    rust_target=$1
    arch_label=$2
    binary="$root/target/$rust_target/release/rust-sql-studio"
    stage="$dist/dmg-stage-$arch_label"
    app="$stage/$app_name.app"
    arch_dir="$dist/macos-$arch_label"
    dmg="$dist/Rust-SQL-Studio-$version-macos-$arch_label.dmg"
    pkg="$dist/Rust-SQL-Studio-$version-macos-$arch_label.pkg"

    echo "Building release binary for $arch_label ($rust_target)..."
    # A .app links AppKit dynamically; do not pass +crt-static.
    (cd "$root" && cargo build --release --target "$rust_target" --manifest-path "$root/Cargo.toml")

    if [ ! -x "$binary" ]; then
        echo "Missing binary: $binary" >&2
        exit 1
    fi

    rm -rf "$app" "$arch_dir"
    mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"

    cp "$binary" "$app/Contents/MacOS/rust-sql-studio"
    chmod 755 "$app/Contents/MacOS/rust-sql-studio"

    sed -e "s/__VERSION__/$version/g" -e "s/__BUNDLE_ID__/$bundle_id/g" \
        "$root/packaging/macos/Info.plist" > "$app/Contents/Info.plist"
    printf 'APPL????' > "$app/Contents/PkgInfo"
    cp "$dist/AppIcon.icns" "$app/Contents/Resources/AppIcon.icns"

    # Ad-hoc signature so the bundle is a valid app on this Mac.
    # Other Macs still need a Developer ID signature and notarization.
    codesign --force --sign - "$app/Contents/MacOS/rust-sql-studio"
    codesign --force --sign - "$app"

    rm -f "$stage/Applications"
    ln -s /Applications "$stage/Applications"

    rm -f "$dmg"
    hdiutil create -volname "$app_name" -srcfolder "$stage" -ov -format UDZO "$dmg" >/dev/null

    mkdir -p "$arch_dir"
    cp -R "$app" "$arch_dir/$app_name.app"

    rm -f "$pkg"
    COPYFILE_DISABLE=1 pkgbuild \
        --component "$arch_dir/$app_name.app" \
        --install-location /Applications \
        --identifier "$bundle_id" \
        --version "$version" \
        "$pkg"
    # pkgbuild records resource-fork sidecars (._*) when it cannot copy
    # xattrs. Those extra files inside the bundle fail code signature checks
    # after installation, so rebuild the payload without them and owned by root.
    strip_pkg_sidecars "$pkg"

    rm -rf "$stage"
    echo "  App:  $arch_dir/$app_name.app"
    echo "  Disk: $dmg"
    echo "  Pkg:  $pkg"
}

if [ "$(uname -s)" != "Darwin" ]; then
    echo "This packager only runs on macOS." >&2
    exit 1
fi

root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)
app_name="Rust SQL Studio"
bundle_id="app.rust-sql-studio"
dist="$root/dist"

# Match Info.plist LSMinimumSystemVersion so Intel builds from a newer SDK
# still launch on macOS 12.
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-12.0}"

mkdir -p "$dist"
# Drop the un-suffixed stage left by the previous single-arch packager.
rm -rf "$dist/dmg-stage"
ensure_targets
build_icns

package_arch aarch64-apple-darwin arm64
package_arch x86_64-apple-darwin x86_64

rm -f "$dist/AppIcon.icns"
echo "Built Apple Silicon (arm64) and Intel (x86_64) installers in $dist"
