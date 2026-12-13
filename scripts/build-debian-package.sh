#!/usr/bin/env bash
set -euo pipefail

project_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
version="${KGEN_DEB_VERSION:?Set KGEN_DEB_VERSION to the Debian package version}"
dist_dir="${KGEN_DIST_DIR:-$project_root/dist}"
binary="$project_root/target/release/kgen-view"

if [[ ! "$version" =~ ^[0-9][A-Za-z0-9.+:~-]*$ ]]; then
    printf 'Invalid Debian package version: %s\n' "$version" >&2
    exit 2
fi
if [[ ! -x "$binary" ]]; then
    printf 'Linux release binary was not found: %s\n' "$binary" >&2
    exit 1
fi

temporary_root="$(mktemp -d)"
trap 'rm -rf -- "$temporary_root"' EXIT
package_root="$temporary_root/kgen-view"
package_file="$temporary_root/kgen-view_${version}_amd64.deb"
pdfium_runtime="$temporary_root/pdfium-runtime"

bash "$project_root/scripts/prepare-pdf-runtime.sh" "$pdfium_runtime"

install -Dm755 "$binary" "$package_root/usr/bin/kgen-view"
install -Dm755 "$project_root/scripts/linux-capture.py" "$package_root/usr/lib/kgen-view/capture"
install -Dm755 "$pdfium_runtime/libpdfium.so" \
    "$package_root/usr/lib/kgen-view/libpdfium.so"
install -Dm644 "$project_root/resources/linux/kgen-view.desktop" \
    "$package_root/usr/share/applications/kgen-view.desktop"
install -Dm644 "$project_root/resources/linux/kgen-view.xml" \
    "$package_root/usr/share/mime/packages/kgen-view.xml"
install -Dm644 "$project_root/resources/kgen-view-logo.png" \
    "$package_root/usr/share/icons/hicolor/256x256/apps/kgen-view.png"
install -Dm644 "$project_root/LICENSE" \
    "$package_root/usr/share/doc/kgen-view/copyright"
install -Dm644 "$pdfium_runtime/LICENSE" \
    "$package_root/usr/share/doc/kgen-view/pdfium/LICENSE"
install -Dm644 "$pdfium_runtime/THIRD-PARTY.txt" \
    "$package_root/usr/share/doc/kgen-view/pdfium/THIRD-PARTY.txt"
cp -a "$pdfium_runtime/licenses" "$package_root/usr/share/doc/kgen-view/pdfium/licenses"

installed_size="$(du -sk "$package_root/usr" | cut -f1)"
mkdir -p "$package_root/DEBIAN"
cat > "$package_root/DEBIAN/control" <<EOF
Package: kgen-view
Version: $version
Section: graphics
Priority: optional
Architecture: amd64
Installed-Size: $installed_size
Maintainer: Spinnin34 <123275059+Spinnin34@users.noreply.github.com>
Homepage: https://github.com/Spinnin34/KGen-View
Depends: libc6 (>= 2.35), libdbus-1-3, libegl1, libegl-mesa0, libfontconfig1, libfreetype6, libgcc-s1, libgl1, libgl1-mesa-dri, libglx-mesa0, libstdc++6, libwayland-client0, libwayland-cursor0, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxrandr2, libxkbcommon-x11-0, libxkbcommon0, shared-mime-info, xdg-utils, libglib2.0-bin, mpv, scrot, python3-gi, xdg-desktop-portal
Recommends: xdg-desktop-portal-gtk | xdg-desktop-portal-kde
Description: Native image and PDF viewer
 KGen View opens common raster formats, SVG, JPEG XL, AVIF and DDS images.
 It also reads PDF documents with page navigation, text search and zoom.
 Image editing includes folder navigation, zoom, crop, rotation and image export.
 Video playback uses mpv.
EOF

mkdir -p "$dist_dir"
dpkg-deb --build --root-owner-group "$package_root" "$package_file" >/dev/null
dpkg-deb --info "$package_file" >/dev/null
mv -- "$package_file" "$dist_dir/KGenView-Debian-amd64.deb"
printf 'Created %s\n' "$dist_dir/KGenView-Debian-amd64.deb"
