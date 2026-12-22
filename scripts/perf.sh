#!/bin/sh
# Spec §4 acceptance: idle CPU <= 3 % of one core and RSS <= 150 MB with 20 tiles.
# 20 idle shells on a private tmux server, the release app on top, launched on workspace 1
# through scripts/screenshot.sh. Prints one line per metric; exit 1 when a target is missed.
# Only ever touches the private tmux server "tc-perf-<pid>" and the app instance it starts.
set -u

cd "$(dirname "$0")/.." || exit 1
APP=target/release/tmuxcanvas
SOCK=tc-perf-$$
SESSIONS=20
WARMUP=10
SAMPLES=30
RSS_LIMIT_MB=150
CPU_LIMIT=3

if [ ! -x "$APP" ]; then
    echo "perf.sh: $APP not found. Build it first: cargo build --release" >&2
    exit 1
fi
command -v tmux >/dev/null || { echo "perf.sh: tmux not found" >&2; exit 1; }

T="tmux -L $SOCK -f /dev/null"
pid=

cleanup() {
    [ -n "$pid" ] && scripts/screenshot.sh stop >/dev/null 2>&1
    pid=
    # tmux 3.7 leaves the socket file behind after kill-server; remove only our own.
    sock=$($T display -p '#{socket_path}' 2>/dev/null)
    $T kill-server 2>/dev/null
    case "$sock" in */"$SOCK") rm -f "$sock" ;; esac
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# CPU time used so far (user + system) in clock ticks, from /proc/<pid>/stat fields 14 and 15.
cpu_ticks() {
    sed 's/.*) //' "/proc/$1/stat" | awk '{ print $12 + $13 }'
}

# RSS in kB, or nothing once the app has exited (a zombie reports 0).
rss_kb() {
    r=$(ps -o rss= -p "$1" 2>/dev/null | tr -d ' ')
    [ -n "$r" ] && [ "$r" -gt 0 ] && echo "$r"
}

i=1
while [ "$i" -le "$SESSIONS" ]; do
    $T new -d -s "s$i" -x 120 -y 40 || exit 1
    i=$((i + 1))
done

# A second instance refuses to start (single-instance lock): quit a running tmuxcanvas first.
scripts/screenshot.sh launch --local-socket "$SOCK" || exit 1
pid=$(cat target/shot/app.pid)

echo "warming up for $WARMUP s..." >&2
sleep "$WARMUP"
[ -n "$(rss_kb "$pid")" ] || { echo "perf.sh: the app exited during warm-up" >&2; exit 1; }

echo "sampling for $SAMPLES s..." >&2
hz=$(getconf CLK_TCK)
cpu0=$(cpu_ticks "$pid")
n=0 max=0
while [ "$n" -lt "$SAMPLES" ]; do
    rss=$(rss_kb "$pid") || { echo "perf.sh: the app exited while sampling" >&2; exit 1; }
    [ "$rss" -gt "$max" ] && max=$rss
    n=$((n + 1))
    sleep 1
done
cpu1=$(cpu_ticks "$pid")
sessions=$($T ls 2>/dev/null | grep -vc '^__tmuxcanvas:')

# ps pcpu is a lifetime average that includes startup, so CPU % comes from CPU time used while
# sampling.
awk -v max="$max" -v c0="$cpu0" -v c1="$cpu1" -v hz="$hz" -v secs="$SAMPLES" -v n="$sessions" \
    -v rl="$RSS_LIMIT_MB" -v cl="$CPU_LIMIT" '
    BEGIN {
        cpu = (c1 - c0) / hz * 100 / secs; rss = max / 1024
        printf "idle_cpu_pct %.2f\n", cpu
        printf "rss_mb %.1f\n", rss
        printf "sessions %d\n", n
        exit (cpu > cl || rss > rl) ? 1 : 0
    }'
