#!/bin/sh
# Rebuilds every icon file from assets/app-icon/source/draw_icon.py.
# Needs python3, rsvg-convert and ImageMagick.
set -eu
cd "$(dirname "$0")/../assets/app-icon"
python3 source/draw_icon.py
id=io.github.jlrosssc.padcraft
for s in 16 24 32 48 64 128 256 512; do
  mkdir -p "hicolor/${s}x${s}/apps"
  rsvg-convert -w "$s" -h "$s" padcraft.svg -o "hicolor/${s}x${s}/apps/$id.png"
done
mkdir -p hicolor/scalable/apps
cp padcraft.svg "hicolor/scalable/apps/$id.svg"
rsvg-convert -w 1024 -h 1024 padcraft.svg -o padcraft-1024.png
magick hicolor/16x16/apps/$id.png hicolor/32x32/apps/$id.png hicolor/48x48/apps/$id.png hicolor/256x256/apps/$id.png padcraft.ico
