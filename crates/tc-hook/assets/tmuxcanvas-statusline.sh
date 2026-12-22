#!/bin/sh
# tmuxcanvas-hook-version: 10
# tmuxcanvas statusLine wrapper for Claude Code. Usage: tmuxcanvas-statusline.sh [--tee], the
# statusLine JSON on stdin. Records the account's rate limits in the global tmux option
# @tc_usage (entries "<name>:<p5>:<r5>:<p7>:<r7>:<seen>", space-separated). With --tee it then
# prints the JSON for the user's own command, which settings.json pipes it into
# (`… --tee | {⏎<command>⏎}`), so that command still runs in Claude Code's shell. Needs no jq
# (sh, sed, tr). Recording failures are silent; always exits 0.

in=$(cat 2>/dev/null)

# A rate-limit window's number: key $2 inside the object "$1":{...} of $in (digits, optional fraction).
num() {
    printf '%s\n' "$in" | tr '\n\r' '  ' 2>/dev/null \
        | sed -n -E "s/.*\"$1\"[ ]*:[ ]*\{([^}]*)\}.*/\\1/p" 2>/dev/null \
        | sed -n -E "s/.*\"$2\"[ ]*:[ ]*([0-9]+(\\.[0-9]+)?).*/\\1/p" 2>/dev/null
}

record() {
    [ -n "${TMUX-}" ] || return 0
    case $in in *'"rate_limits"'*) ;; *) return 0 ;; esac
    p5=$(num five_hour used_percentage); r5=$(num five_hour resets_at)
    p7=$(num seven_day used_percentage); r7=$(num seven_day resets_at)
    [ -n "$p5$r5$p7$r7" ] || return 0
    # Account name: $CLAUDE_CONFIG_DIR's basename, one leading '.' and then 'claude-' stripped.
    d=${CLAUDE_CONFIG_DIR-}
    while case $d in */) true ;; *) false ;; esac; do d=${d%/}; done
    b=${d##*/}
    b=${b#.}
    case $b in claude-?*) b=${b#claude-} ;; claude-) b=claude ;; esac
    name=$(printf '%s' "$b" | tr -cd 'A-Za-z0-9_.-' 2>/dev/null)
    [ -n "$name" ] || name=claude
    cur=$(tmux show -gqv @tc_usage 2>/dev/null)
    new=
    for e in $cur; do
        case $e in "$name":*) ;; *) new="$new$e " ;; esac
    done
    # shortcut: read-modify-write races with another account's statusLine; the lost entry returns on its next refresh (~3 s). Upgrade to per-account options if that ever shows.
    tmux set -gq @tc_usage "$new$name:$p5:$r5:$p7:$r7:$(date +%s 2>/dev/null)" >/dev/null 2>&1
}
record >/dev/null 2>&1

[ "${1-}" = --tee ] && printf '%s\n' "$in"
exit 0
