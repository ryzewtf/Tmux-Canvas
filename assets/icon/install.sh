#!/bin/sh
# Installs the icon and launcher entry for the current user.
set -eu
cd "$(dirname "$0")"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
install -Dm644 tmuxcanvas.svg "$data/icons/hicolor/scalable/apps/tmuxcanvas.svg"
for s in 16 22 24 32 48 64 128 256 512; do
  mkdir -p "$data/icons/hicolor/${s}x$s/apps"
  rsvg-convert -w "$s" -h "$s" tmuxcanvas.svg -o "$data/icons/hicolor/${s}x$s/apps/tmuxcanvas.png"
done
entry="$data/applications/tmuxcanvas.desktop"
# Keep an existing entry (it may have its own Exec path); only point it at the icon.
if [ -f "$entry" ]; then
  sed -i 's/^Icon=.*/Icon=tmuxcanvas/' "$entry"
else
  # Launchers often lack ~/.cargo/bin on PATH, so write the absolute path.
  bin=$(command -v tmuxcanvas) || { echo "tmuxcanvas not found on PATH; run cargo install first" >&2; exit 1; }
  mkdir -p "$data/applications"
  sed "s|^Exec=.*|Exec=$bin|" tmuxcanvas.desktop > "$entry"
fi
# Makes GTK drop a stale icon cache.
touch "$data/icons/hicolor"
