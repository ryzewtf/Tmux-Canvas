#!/usr/bin/env bash
# See the real app the way the user does: launch it on Hyprland workspace 1 (silently, no
# focus steal) and capture its window with `grim -T`, which works while workspace 1 is hidden.
#
#   scripts/screenshot.sh launch [APP ARGS...]   (re)start the app on workspace 1
#   scripts/screenshot.sh shot [OUT.png] [--crop X,Y,W,H] [--zoom N]
#                                                capture its window at native resolution
#                                                (default target/shot/latest.png). Also writes
#                                                <out>-q{1..4}.png: 1:1 quadrants small enough
#                                                that an image viewer won't downscale them.
#                                                --crop/--zoom write <out>-crop.png, enlarged N×
#                                                with nearest-neighbour so pixels stay pixels.
#   scripts/screenshot.sh stop                   stop the instance this script started
#   scripts/screenshot.sh log                    tail the app's stderr log
#
# Env: BIN=path to the binary (default target/release/tmuxcanvas, else ~/.local/bin/tmuxcanvas)
#      RUST_LOG (default info). Needs grim >= 1.5, jq, hyprctl, gcc, wayland-scanner.
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=target/shot
mkdir -p "$OUT"
PIDF=$OUT/app.pid
LOG=$OUT/app.log
LISTER=$OUT/toplevels
XML=/usr/share/wayland-protocols/staging/ext-foreign-toplevel-list/ext-foreign-toplevel-list-v1.xml

build_lister() {
  [[ $LISTER -nt scripts/shot/toplevels.c ]] && return
  wayland-scanner client-header "$XML" "$OUT/ext-foreign-toplevel-list-v1-client-protocol.h"
  wayland-scanner private-code "$XML" "$OUT/ext-foreign-toplevel-list-v1-protocol.c"
  # shellcheck disable=SC2046
  gcc -O2 -Wall -Wextra -I"$OUT" -o "$LISTER" scripts/shot/toplevels.c \
    "$OUT/ext-foreign-toplevel-list-v1-protocol.c" $(pkg-config --cflags --libs wayland-client)
}

running_pid() {
  [[ -f $PIDF ]] || return 1
  local p; p=$(<"$PIDF")
  [[ $(ps -o comm= -p "$p" 2>/dev/null) == tmuxcanvas ]] && echo "$p"
}

stop() {
  local p
  if p=$(running_pid); then
    kill "$p"
    for _ in $(seq 50); do kill -0 "$p" 2>/dev/null || break; sleep 0.1; done
    echo "stopped $p"
  fi
  rm -f "$PIDF"
}

launch() {
  stop
  local bin=${BIN:-}
  if [[ -z $bin ]]; then
    bin=$PWD/target/release/tmuxcanvas
    [[ -x $bin ]] || bin=$HOME/.local/bin/tmuxcanvas
  fi
  local before; before=$(hyprctl clients -j | jq '[.[]|select(.class=="tmuxcanvas")|.pid]')
  local cmd; cmd="exec env RUST_LOG=${RUST_LOG:-info} $(printf '%q ' "$bin" "$@")>$(printf '%q' "$PWD/$LOG") 2>&1"
  # Lua long string: no escaping of the shell command needed.
  hyprctl dispatch "hl.dsp.exec_cmd([==[sh -c '${cmd//\'/\'\\\'\'}']==], { workspace = '1 silent' })" >/dev/null
  local pid=""
  for _ in $(seq 100); do
    pid=$(hyprctl clients -j | jq --argjson b "$before" \
      '[.[]|select(.class=="tmuxcanvas" and (.pid as $p|$b|index($p)|not))|.pid][0] // empty')
    [[ -n $pid ]] && break
    sleep 0.1
  done
  [[ -n $pid ]] || { echo "app window never appeared; see $LOG" >&2; exit 1; }
  echo "$pid" >"$PIDF"
  local ws; ws=$(hyprctl clients -j | jq --argjson p "$pid" '.[]|select(.pid==$p)|.workspace.id')
  echo "launched $bin (pid $pid) on workspace $ws; log: $LOG"
}

shot() {
  build_lister
  local out="" crop="" zoom=1
  while (($#)); do
    case $1 in
      --crop) crop=$2; shift 2 ;;
      --zoom) zoom=$2; shift 2 ;;
      *) out=$1; shift ;;
    esac
  done
  out=${out:-$OUT/latest.png}
  # The toplevel list carries no pid; it is in creation order, so the last one is newest.
  local ids; ids=$("$LISTER" | awk -F'\t' '$2=="tmuxcanvas"{print $1}')
  [[ -n $ids ]] || { echo "no tmuxcanvas window" >&2; exit 1; }
  if [[ $(wc -l <<<"$ids") -gt 1 ]]; then
    echo "warning: $(wc -l <<<"$ids") tmuxcanvas windows; capturing the newest" >&2
  fi
  grim -l 0 -T "$(tail -1 <<<"$ids")" "$out"
  local base=${out%.png}
  magick "$out" -crop 2x2@ +repage -scene 1 "$base-q%d.png"
  echo "$out ($(magick identify -format '%wx%h' "$out")); quadrants $base-q1..4.png"
  if [[ -n $crop ]]; then
    IFS=, read -r x y w h <<<"$crop"
    magick "$out" -crop "${w}x${h}+${x}+${y}" +repage -filter point -resize "$((zoom * 100))%" "$base-crop.png"
    echo "$base-crop.png"
  fi
}

case ${1:-} in
  launch) shift; launch "$@" ;;
  shot) shift; shot "$@" ;;
  stop) stop ;;
  log) tail -n "${2:-40}" "$LOG" ;;
  *) sed -n '2,18p' "$0"; exit 2 ;;
esac
