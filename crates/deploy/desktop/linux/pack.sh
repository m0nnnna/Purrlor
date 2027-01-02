#!/usr/bin/env bash
# Runs in the Dockerfile's `system` image, after build.sh: the .deb and the .tar.gz.
set -euo pipefail

here=/src/deploy/desktop
version=$(sed -n 's/^version = "\(.*\)"/\1/p' /src/app/Cargo.toml | head -1)

work=$(mktemp -d)
root=$work/root
install -Dm755 "$CARGO_TARGET_DIR/release/purrlor-app" "$root/opt/Purrlor/purrlor"
strip "$root/opt/Purrlor/purrlor"
install -Dm644 "$here/linux/purrlor.desktop" "$root/usr/share/applications/purrlor.desktop"
install -Dm644 "$here/linux/net.meowops.purrlor.metainfo.xml" "$root/usr/share/metainfo/net.meowops.purrlor.metainfo.xml"
for size in 16 32 48 64 128 256 512; do
  install -Dm644 "$here/icons/icon-$size.png" "$root/usr/share/icons/hicolor/${size}x${size}/apps/purrlor.png"
done

# What the program is linked against, as dpkg finds it.
mkdir -p "$work/debian"
printf 'Source: purrlor\n\nPackage: purrlor\nArchitecture: amd64\n' > "$work/debian/control"
linked=$(cd "$work" && dpkg-shlibdeps -O root/opt/Purrlor/purrlor | sed -n 's/^shlibs:Depends=//p')
# What it only loads while it runs: for calls and videos (GStreamer; libav plays MP4), for sharing a screen
# (libwebrtc's), for opening links, and for installing an update.
loaded="gstreamer1.0-plugins-base, gstreamer1.0-plugins-good, gstreamer1.0-libav, gstreamer1.0-pulseaudio, \
libva2, libva-drm2, libdrm2, libgbm1, libx11-6, libxext6, libxfixes3, libxdamage1, libxrandr2, libxcomposite1, \
libpipewire-0.3-0, ca-certificates, xdg-utils, pkexec | policykit-1"

mkdir -p "$root/DEBIAN"
cat > "$root/DEBIAN/control" <<CONTROL
Package: purrlor
Version: $version
Architecture: amd64
Maintainer: ${PURRLOR_MAINTAINER:-MeowOps}
Installed-Size: $(du -sk --exclude=DEBIAN "$root" | cut -f1)
Depends: $linked, $loaded
Recommends: xdg-desktop-portal
Section: net
Priority: optional
Homepage: https://github.com/m0nnnna/Purrlor
Description: Purrlor desktop app
 Chat, calls and posts on your own Purrlor server, with a tray icon, keys that work
 while another window is in front, and updates.
CONTROL
install -m755 "$here/linux/postinst" "$here/linux/postrm" "$root/DEBIAN/"
dpkg-deb --root-owner-group --build "$root" /out/purrlor_amd64.deb

plain=$work/purrlor-$version-linux-x86_64
install -Dm755 "$root/opt/Purrlor/purrlor" "$plain/purrlor"
cp "$here/linux/purrlor.desktop" "$here/linux/README.txt" "$plain/"
cp "$here/icons/icon-256.png" "$plain/purrlor.png"
tar -C "$work" --owner=0 --group=0 -czf "/out/purrlor-$version-linux-x86_64.tar.gz" "$(basename "$plain")"
rm -rf "$work"
