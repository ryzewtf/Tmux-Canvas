#!/bin/sh
# tmuxcanvas-hook-version: 10
# Marks panes whose Claude session has a "You should know" card up: @agent_note = "<tag>␟<line>".
# The app starts it every few seconds. Reads the built-in plugin's own store, whose format is
# Claude Code's and may change: anything unrecognised means no note. Always exits 0.
[ -n "${TMUX-}" ] || exit 0
panes=$(tmux list-panes -a -F '#{pane_id} #{@agent_sid}' 2>/dev/null | awk 'NF == 2' | sort -u)
[ -n "$panes" ] || exit 0
# shortcut: relies on the store's 2-space pretty-printing; use a real JSON parser if that changes.
notes=$(cat "$HOME"/.claude/plugins/store/cc-plugin-you-should-know_builtin-*.json \
    "$HOME"/.claude-*/plugins/store/cc-plugin-you-should-know_builtin-*.json 2>/dev/null | awk '
    function val(s) {
        sub(/^ *"[a-z]+": "/, "", s); sub(/",?$/, "", s)
        gsub(/\\\\/, "\001", s); gsub(/\\"/, "\"", s); gsub(/\\\//, "/", s)
        gsub(/\\u[0-9a-fA-F][0-9a-fA-F][0-9a-fA-F][0-9a-fA-F]/, " ", s); gsub(/\\[nrtbf]/, " ", s)
        gsub(/\001/, "\\", s); gsub(/\t/, " ", s)
        return s
    }
    function reset() { id = tag = line = ""; view = 0 }
    function flush() {
        if (id != "" && view && tag != "") {
            v = tag "␟" substr(line, 1, 480); sub(/[ ;\\]*$/, "", v); print id "\t" v
        }
        reset()
    }
    /^    \{/ { reset() }
    /^      "id": "/ { id = val($0) }
    /^      "tag": "/ { tag = val($0) }
    /^      "view": \{/ { view = 1 }
    /^        "line": "/ { line = val($0) }
    /^    \}/ { flush() }' 2>/dev/null)
printf '%s\n' "$panes" | while read -r pane sid; do
    new=$(printf '%s\n' "$notes" | awk -F '\t' -v s="$sid" '$1 == s { print $2; exit }')
    [ "$new" = "$(tmux show -qpv -t "$pane" @agent_note 2>/dev/null)" ] && continue
    if [ -n "$new" ]; then
        tmux set -p -t "$pane" @agent_note "$new"
    else
        tmux set -pu -t "$pane" @agent_note
    fi
done >/dev/null 2>&1
exit 0
