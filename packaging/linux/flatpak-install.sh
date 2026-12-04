#!/bin/sh
# Builds a Flatpak of PadCraft and installs it for the current user.
# Run after `cargo build --release` made inside org.freedesktop.Sdk//26.08. Needs only flatpak.
set -eu
root=$(cd "$(dirname "$0")/../.." && pwd)
id=io.github.jlrosssc.padcraft
work="$root/target/flatpak"
rm -rf "$work/app" && mkdir -p "$work"
flatpak build-init "$work/app" "$id" org.freedesktop.Sdk org.freedesktop.Platform 26.08
f="$work/app/files"
install -Dm755 "$root/target/release/padcraft" "$f/bin/padcraft"
install -Dm755 "$root/target/release/padcraft-cli" "$f/bin/padcraft-cli"
install -Dm644 "$root/packaging/linux/$id.desktop" "$f/share/applications/$id.desktop"
install -Dm644 "$root/packaging/linux/$id.metainfo.xml" "$f/share/metainfo/$id.metainfo.xml"
mkdir -p "$f/share/icons"
cp -R "$root/assets/app-icon/hicolor" "$f/share/icons/"
# Home access: the library is whichever synced folder you choose.
# Talking to org.freedesktop.Flatpak lets the app run `flatpak install` on the host to update itself.
flatpak build-finish "$work/app" --command=padcraft --socket=wayland --socket=fallback-x11 \
  --share=ipc --share=network --device=dri --filesystem=home \
  --talk-name=org.freedesktop.Flatpak
flatpak build-export "$work/repo" "$work/app" stable
flatpak build-bundle --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo "$work/repo" "$work/padcraft.flatpak" "$id" stable
[ "${1:-}" = "--bundle-only" ] && exit 0
flatpak install --user --noninteractive --reinstall "$work/padcraft.flatpak"
