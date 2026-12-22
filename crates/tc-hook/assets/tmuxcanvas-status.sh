#!/bin/sh
# tmuxcanvas-hook-version: 10
# tmuxcanvas status hook for Claude Code. Usage: tmuxcanvas-status.sh <status>, hook payload on stdin.
# Writes @agent_status, @agent_task, @agent_since, @agent_last, @agent_q (the asked questions) and
# @agent_desc (a Bash call's description) on its own tmux pane:
# @agent_last is what Claude last said this turn (read from the transcript), or the options of
# the question it is asking. @agent_prompt (not polled) keeps the turn's prompt, which becomes the
# task again when the turn ends. @agent_subs lists the session's subagents, @agent_sock is its
# messaging socket and @agent_recv the last peer message it received; @agent_idle (not polled) is
# 1 once the main turn is over. @agent_sid (not polled) is the Claude session id;
# tmuxcanvas-notes.sh uses it to set @agent_note, which is dropped here with the session.
# Needs no jq (sh, sed, awk, tail, cut, tr). Always exits 0.

status=${1-}
payload=$(head -c 65536 2>/dev/null | tr '\n\r' '  ' 2>/dev/null)
cat >/dev/null 2>&1 # drain the rest so a big payload never hits a closed pipe
[ -n "${TMUX_PANE-}" ] && [ -n "$status" ] || exit 0
# Settings from version 5 or older send the idle notice as "waiting": it is Done now.
[ "$status" = waiting ] && status=done

# JSON string value after the regex $1 (e.g. `"key":`) in $2, still escaped; the last match wins.
# Escape-aware: any run of non-quote/non-backslash chars or backslash escapes.
jstr() {
    printf '%s\n' "$2" | sed -n -E "s/.*$1\"(([^\"\\\\]|\\\\.)*)\".*/\\1/p" 2>/dev/null
}
# JSON escapes to one plain line of at most $2 bytes: \n \r \t \b \f and \uXXXX (control chars)
# become spaces, spaces squeeze, no literal tab survives (a tab would split the app's
# tab-separated poll line), and no trailing ';' (tmux would split the argument into a second
# command). Bytes, not chars: a multibyte char cut in two is dropped by the app.
plain() {
    printf '%s\n' "$1" | sed -e "s/\\\\\\\\/$BS/g" -e 's/\\"/"/g' -e 's/\\[nrtbf]/ /g' -e 's/\\\//\//g' \
        -e 's/\\u[0-9a-fA-F][0-9a-fA-F][0-9a-fA-F][0-9a-fA-F]/ /g' -e "s/$BS/\\\\/g" 2>/dev/null \
        | tr '\t' ' ' 2>/dev/null | tr -s ' ' 2>/dev/null | cut -b1-"$2" 2>/dev/null \
        | sed -e 's/^ //' -e 's/[ ;\\]*$//' 2>/dev/null
}
BS=$(printf '\001') # stands in for an escaped backslash while the other escapes are undone

# Claude's latest text block this turn in transcript $1, plain, without markdown emphasis:
# assistant lines after the last user line that isn't a tool result, from at most the
# transcript's last 256 KiB.
turn_text() {
    l=$(tail -c 262144 "$1" 2>/dev/null | awk '
        /"role":"user"/ && !/"tool_result"/ { last = "" }
        /"role":"assistant"/ && /"type":"text"/ { last = $0 }
        END { print last }' 2>/dev/null)
    [ -n "$l" ] || return 0
    plain "$(jstr '"type":"text","text":' "$l" | sed -e 's/\*\*//g' -e 's/__//g' -e 's/`//g' 2>/dev/null)" 2400
}

event=$(jstr '"hook_event_name"[[:space:]]*:[[:space:]]*' "$payload")
# The event's own agent_id/agent_type come before tool_input/tool_response/background_tasks,
# which may hold keys of the same name: look only at the part before them.
head=${payload%%\"tool_input\"*}
head=${head%%\"tool_response\"*}
head=${head%%\"background_tasks\"*}
agent=$(jstr '"agent_id"[[:space:]]*:[[:space:]]*' "$head")
now=$(date +%s 2>/dev/null)
# A tab or newline would split the polled line.
sock=$(printf %s "${CLAUDE_CODE_MESSAGING_SOCKET-}" | tr -d '\t\n')
ses=$(jstr '"session_id"[[:space:]]*:[[:space:]]*' "$head" | tr -cd 'A-Za-z0-9_.-' 2>/dev/null)
# A new, resumed or cleared session waits at an empty prompt: nothing to report until its
# first turn. Only auto-compact restarts a session mid-turn.
if [ "$event" = SessionStart ] && [ "$(jstr '"source"[[:space:]]*:[[:space:]]*' "$payload")" != compact ]; then
    status=clear
fi
if [ "$status" = clear ]; then
    tmux set -pu -t "$TMUX_PANE" @agent_status \; set -pu -t "$TMUX_PANE" @agent_task \
        \; set -pu -t "$TMUX_PANE" @agent_since \; set -pu -t "$TMUX_PANE" @agent_last \
        \; set -pu -t "$TMUX_PANE" @agent_prompt \; set -pu -t "$TMUX_PANE" @agent_tool \
        \; set -pu -t "$TMUX_PANE" @agent_ask \; set -pu -t "$TMUX_PANE" @agent_q \
        \; set -pu -t "$TMUX_PANE" @agent_desc \; set -pu -t "$TMUX_PANE" @agent_subs \
        \; set -pu -t "$TMUX_PANE" @agent_idle \; set -pu -t "$TMUX_PANE" @agent_recv \
        \; set -pu -t "$TMUX_PANE" @agent_note >/dev/null 2>&1
    if [ "$event" != SessionStart ]; then
        tmux set -pu -t "$TMUX_PANE" @agent_sock \; set -pu -t "$TMUX_PANE" @agent_sid >/dev/null 2>&1
    else
        [ -n "$sock" ] && tmux set -p -t "$TMUX_PANE" @agent_sock "$sock" >/dev/null 2>&1
        [ -n "$ses" ] && tmux set -p -t "$TMUX_PANE" @agent_sid "$ses" >/dev/null 2>&1
    fi
    exit 0
fi

# @agent_subs after $1 (start, stop or prune): entries that ended over 5 s ago go, a start adds
# "<id>/<type>/<now>" (once), a stop ends the id's entry (or adds an ended one); the newest 20 stay.
subs() {
    tmux show -qpv -t "$TMUX_PANE" @agent_subs 2>/dev/null | awk -v m="$1" -v now="$now" -v id="$sid" -v ty="${stype:-agent}" -v raw="$stype" '
        { for (i = 1; i <= NF; i++) {
            k = split($i, f, "/"); e = $i
            if (k == 4 && now - f[4] > 5) continue
            if (f[1] == id) {
                has = 1
                if (m == "stop" && k == 3) e = e "/" now
                if (m == "start") e = id "/" ty "/" now  # restarted: running again
            }
            l[++n] = e
        } }
        END {
            # A stop with no start and no type is a hidden Claude Code helper: skip it.
            if (m != "prune" && !has && !(m == "stop" && raw == "")) l[++n] = id "/" ty "/" now (m == "stop" ? "/" now : "")
            for (i = (n > 20 ? n - 19 : 1); i <= n; i++) printf "%s%s", (o++ ? " " : ""), l[i]
            print ""
        }' 2>/dev/null
}
sid=$(printf %s "$agent" | tr -cd 'A-Za-z0-9_.:-' 2>/dev/null)
stype=$(jstr '"agent_type"[[:space:]]*:[[:space:]]*' "$head" | tr -cd 'A-Za-z0-9_.:-' 2>/dev/null)
case $event in
SubagentStart)
    [ -n "$sid" ] && tmux set -p -t "$TMUX_PANE" @agent_subs "$(subs start)" >/dev/null 2>&1
    exit 0
    ;;
SubagentStop) [ -n "$sid" ] && tmux set -p -t "$TMUX_PANE" @agent_subs "$(subs stop)" >/dev/null 2>&1 ;;
UserPromptSubmit)
    # Here, not in the final `set`: the asks block below may exit, and the turn is live anyway.
    set -- set -pu -t "$TMUX_PANE" @agent_idle
    l=$(subs prune)
    if [ -n "$l" ]; then
        set -- "$@" \; set -p -t "$TMUX_PANE" @agent_subs "$l"
    else
        set -- "$@" \; set -pu -t "$TMUX_PANE" @agent_subs
    fi
    # A peer session's message: the prompt starts <cross-session-message from=\"uds:...\">.
    from=$(jstr '"prompt"[[:space:]]*:[[:space:]]*' "$payload" \
        | sed -n -E 's/^<cross-session-message[^>]*from=\\"(([^"\\]|\\[^"])*)\\".*/\1/p' 2>/dev/null \
        | tr -cd 'A-Za-z0-9_.:/-' 2>/dev/null)
    if [ -n "$from" ]; then
        pid=$(jstr '"prompt_id"[[:space:]]*:[[:space:]]*' "$payload" | tr -cd 'A-Za-z0-9_.:-' 2>/dev/null)
        set -- "$@" \; set -p -t "$TMUX_PANE" @agent_recv "$from $now $pid"
    fi
    tmux "$@" >/dev/null 2>&1
    ;;
esac

cur=$(tmux show -qpv -t "$TMUX_PANE" @agent_status 2>/dev/null)
# The idle notice ends a turn; at a new or cleared prompt there is none, and a pending question
# stays Asking.
idle=
[ "$event" = Notification ] && [ "$status" = done ] && idle=1
[ -n "$idle" ] && { [ -z "$cur" ] || [ "$cur" = asking ]; } && exit 0
# @agent_ask (not polled) lists the open prompts, one "<owner>/<tool>" word each: a question or
# permission prompt of the main agent ("main") or of a subagent (its agent_id: a subagent's hooks
# run in this pane too). Several can be open at once. While any is, the pane stays Asking and no
# other event changes it. The owner's next step closes one: its PostToolUse(Failure) of that
# tool; for a subagent, its next PreToolUse (a denial sends no event) or its end; for the main
# agent, the end of its turn (Stop, Interrupt for Esc or a denial, a new prompt).
tool=$(jstr '"tool_name"[[:space:]]*:[[:space:]]*' "$payload")
owner=${agent:-main}
asks=$(tmux show -qpv -t "$TMUX_PANE" @agent_ask 2>/dev/null)
open=
for a in $asks; do
    case $event:$a in
    PostToolUse:"$owner/$tool" | PostToolUseFailure:"$owner/$tool") continue ;;
    esac
    case $event:$a in
    PreToolUse:"$owner"/* | SubagentStop:"$owner"/*) [ -n "$agent" ] && continue ;;
    UserPromptSubmit:main/* | Stop:main/* | Interrupt:main/*) [ -z "$agent" ] && continue ;;
    esac
    open="$open $a"
done
added=
case $event:$tool in
PermissionRequest:?* | PreToolUse:AskUserQuestion)
    case "$open " in *" $owner/$tool "*) ;; *) open="$open $owner/$tool" ;; esac
    added=1
    ;;
esac
open=${open# }
if [ -z "$added" ] && { [ -n "$open" ] || { [ "$event" = SubagentStop ] && [ "$open" = "$asks" ]; }; }; then
    [ "$open" != "$asks" ] && tmux set -p -t "$TMUX_PANE" @agent_ask "$open" >/dev/null 2>&1
    exit 0
fi
# Once the main turn is over a subagent's events (background subagents run on) leave the pane
# alone, except that its prompt shows Asking and closing the last open prompt returns to Done.
back=
if [ -n "$agent" ] && [ -z "$added" ] && [ "$(tmux show -qpv -t "$TMUX_PANE" @agent_idle 2>/dev/null)" = 1 ]; then
    [ -n "$asks" ] || exit 0 # here nothing is open: with none before either, nothing changed
    back=1
fi
# A tool event's task is "<tool>: <its main input>" (just "<tool>" when it has none we know).
fields='prompt command question message'
case $event in
PreToolUse | PostToolUse | PostToolUseFailure | PermissionRequest)
    case $tool in
    Bash) fields=command ;;
    Edit | Write | Read) fields=file_path ;;
    NotebookEdit) fields=notebook_path ;;
    WebFetch) fields=url ;;
    Grep | Glob) fields=pattern ;;
    AskUserQuestion) fields=question ;;
    *) fields= ;;
    esac
    ;;
esac
# The hook runs for every tool; only Bash and a question change the status.
if [ "$event" = PreToolUse ]; then
    case $tool in
    Bash) status=running ;;
    AskUserQuestion) status=asking ;;
    *) status=${cur:-working} ;;
    esac
fi
[ -n "$added" ] && status=asking
[ -n "$back" ] && status=done

task=
for field in $fields; do
    task=$(jstr "\"$field\"[[:space:]]*:[[:space:]]*" "$payload")
    [ -n "$task" ] && break
done
# AskUserQuestion: every question, "M<US>question<US>label..." joined by <RS> (U+241F, U+241E),
# M = 1 for multi-select; the task is the first question.
qraw=
if [ "$tool" = AskUserQuestion ]; then
    # shortcut: assumes each question object lists "question" before its "multiSelect" (Claude Code's own order); a reordered object would give multiSelect to the previous question.
    qraw=$(printf '%s\n' "$payload" | awk '{
        s = $0
        while (match(s, /"(question|label)"[ ]*:[ ]*"([^"\\]|\\.)*"|"multiSelect"[ ]*:[ ]*(true|false)/)) {
            t = substr(s, RSTART, RLENGTH); s = substr(s, RSTART + RLENGTH)
            if (t ~ /^"multiSelect"/) { if (n) m[n] = (t ~ /true$/); continue }
            v = t; sub(/^"[a-z]+"[ ]*:[ ]*"/, "", v); sub(/"$/, "", v)
            if (t ~ /^"question"/) { n++; q[n] = v; m[n] = 0; o[n] = "" } else if (n) o[n] = o[n] "␟" v
        }
    } END { for (i = 1; i <= n; i++) printf "%s%d␟%s%s", (i > 1 ? "␞" : ""), m[i], q[i], o[i] }' 2>/dev/null)
    first=$(printf '%s\n' "$qraw" | sed -e 's/^[01]␟//' -e 's/␟.*//' -e 's/␞.*//' 2>/dev/null)
    [ -n "$first" ] && task=$first
fi
# A finished background command arrives as a synthetic prompt of XML: keep its summary.
case $task in
'<task-notification>'*)
    sum=$(printf '%s\n' "$task" | sed -n 's/.*<summary>\(.*\)<\/summary>.*/\1/p' 2>/dev/null)
    task=${sum:-Background task finished}
    ;;
'<agent-message'*) task="Subagent reported back" ;;
esac
case $tool in
'' | AskUserQuestion) ;;
*) task="$tool${task:+: $task}" ;;
esac
[ "$event" = PermissionRequest ] && [ "$tool" != AskUserQuestion ] && task="Allow $task"
# Unescaped once only: a second pass would turn a literal `\n` (from `\\n`) into a space.
[ -n "$task" ] && task=$(plain "$task" 480)

# @agent_last: `set` to $detail, `unset`, or left alone (empty).
tp=$(jstr '"transcript_path"[[:space:]]*:[[:space:]]*' "$payload" | sed -e 's/\\"/"/g' -e 's/\\\\/\\/g' 2>/dev/null)
case $event in
UserPromptSubmit | SessionStart) last_op=unset ;;
Notification) last_op= ; [ -n "$idle" ] && last_op=transcript ;; # asking keeps its detail
PreToolUse | PermissionRequest)
    case $payload in
    *'"tool_name"'*'"AskUserQuestion"'*) last_op=options ;;
    *) last_op=transcript ;;
    esac
    ;;
*) last_op=transcript ;;
esac
detail=
case $last_op in
options)
    # every option label, " · " between them (POSIX awk; escapes stay for plain())
    detail=$(printf '%s\n' "$payload" | awk '{
        s = $0; out = ""
        while (match(s, /"label"[ ]*:[ ]*"([^"\\]|\\.)*"/)) {
            v = substr(s, RSTART, RLENGTH); sub(/^"label"[ ]*:[ ]*"/, "", v); sub(/"$/, "", v)
            out = out (out == "" ? "" : " · ") v; s = substr(s, RSTART + RLENGTH)
        }
        print out
    }' 2>/dev/null)
    detail=$(plain "$detail" 2400)
    last_op=set
    ;;
transcript)
    if [ -n "$tp" ] && [ -r "$tp" ]; then
        detail=$(turn_text "$tp")
        last_op=set
    else
        last_op=
    fi
    ;;
esac
[ "$last_op" = set ] && [ -z "$detail" ] && last_op=unset

# A Notification's message is generic ("Claude needs your permission", "Claude is waiting for
# your input"); keep the more specific task an earlier hook recorded. A permission prompt keeps
# it only if this turn's PreToolUse wrote it (@agent_tool, not polled, holds what that wrote).
if [ "$event" = Notification ]; then
    prev=$(tmux show -qpv -t "$TMUX_PANE" @agent_task 2>/dev/null)
    wrote=$(tmux show -qpv -t "$TMUX_PANE" @agent_tool 2>/dev/null)
    if [ -n "$prev" ]; then
        [ "$status" = asking ] && [ "$wrote" = "$prev" ] && task=
    fi
    [ -n "$idle" ] && task= # never the generic message; the prompt comes back below
    [ -n "$open" ] && task=  # a PermissionRequest already named the open prompt
fi

# @agent_q / @agent_desc: `set`, `unset`, or left alone (Notification and the rest).
q_op=; desc_op=
case $event in
PreToolUse)
    q_op=unset; desc_op=unset
    [ -n "$qraw" ] && q_op=set
    # A clipped value would lose options of the last question; no value makes the card use the screen.
    [ "$(printf %s "$qraw" | wc -c)" -gt 2400 ] && q_op=unset
    if [ "$tool" = Bash ]; then
        d=$(jstr '"description"[[:space:]]*:[[:space:]]*' "$payload")
        [ -n "$d" ] && d=$(plain "$d" 240)
        [ -n "$d" ] && desc_op=set
    fi
    ;;
PostToolUse | UserPromptSubmit | Stop | SessionStart | Interrupt | PostToolUseFailure) q_op=unset; desc_op=unset ;;
esac

# The turn's prompt is the task once the turn is over (not its last tool or question).
prompt_op=
case $event in
UserPromptSubmit) [ -n "$task" ] && prompt_op=set ;;
SessionStart) prompt_op=unset ;;
Stop | Interrupt | Notification)
    if [ "$event" != Notification ] || [ -n "$idle" ]; then
        p=$(tmux show -qpv -t "$TMUX_PANE" @agent_prompt 2>/dev/null)
        [ -n "$p" ] && task=$p
    fi
    ;;
esac
if [ -n "$back" ]; then
    p=$(tmux show -qpv -t "$TMUX_PANE" @agent_prompt 2>/dev/null)
    [ -n "$p" ] && task=$p
fi

set -- set -p -t "$TMUX_PANE" @agent_status "$status"
[ -n "$task" ] && set -- "$@" \; set -p -t "$TMUX_PANE" @agent_task "$task"
case $prompt_op in
set) set -- "$@" \; set -p -t "$TMUX_PANE" @agent_prompt "$task" ;;
unset) set -- "$@" \; set -pu -t "$TMUX_PANE" @agent_prompt ;;
esac
case $event in
PreToolUse) [ -n "$task" ] && set -- "$@" \; set -p -t "$TMUX_PANE" @agent_tool "$task" ;;
UserPromptSubmit | SessionStart) set -- "$@" \; set -pu -t "$TMUX_PANE" @agent_tool ;;
esac
if [ "$open" != "$asks" ]; then
    if [ -n "$open" ]; then
        set -- "$@" \; set -p -t "$TMUX_PANE" @agent_ask "$open"
    else
        set -- "$@" \; set -pu -t "$TMUX_PANE" @agent_ask
    fi
fi
[ "$cur" != "$status" ] && set -- "$@" \; set -p -t "$TMUX_PANE" @agent_since "$now"
# The main turn is over (Stop, Esc, or the idle notice of an interrupted turn).
case $event in
Stop | Interrupt) [ -z "$agent" ] && set -- "$@" \; set -p -t "$TMUX_PANE" @agent_idle 1 ;;
esac
[ -n "$idle" ] && set -- "$@" \; set -p -t "$TMUX_PANE" @agent_idle 1
[ -n "$sock" ] && set -- "$@" \; set -p -t "$TMUX_PANE" @agent_sock "$sock"
[ -n "$ses" ] && set -- "$@" \; set -p -t "$TMUX_PANE" @agent_sid "$ses"
case $q_op in
set) set -- "$@" \; set -p -t "$TMUX_PANE" @agent_q "$(plain "$qraw" 2400)" ;;
unset) set -- "$@" \; set -pu -t "$TMUX_PANE" @agent_q ;;
esac
case $desc_op in
set) set -- "$@" \; set -p -t "$TMUX_PANE" @agent_desc "$d" ;;
unset) set -- "$@" \; set -pu -t "$TMUX_PANE" @agent_desc ;;
esac
case $last_op in
set) set -- "$@" \; set -p -t "$TMUX_PANE" @agent_last "$detail" ;;
unset) set -- "$@" \; set -pu -t "$TMUX_PANE" @agent_last ;;
esac
tmux "$@" >/dev/null 2>&1

# Stop can run before Claude Code writes the turn's final text: read again a moment later, in
# the background (stdio closed, so Claude Code isn't kept waiting), unless a new turn started.
if [ "$event" = Stop ] && [ -n "$tp" ] && [ -r "$tp" ]; then
    since=$(tmux show -qpv -t "$TMUX_PANE" @agent_since 2>/dev/null)
    (
        sleep 1
        [ "$(tmux show -qpv -t "$TMUX_PANE" @agent_status 2>/dev/null)" = done ] || exit 0
        [ "$(tmux show -qpv -t "$TMUX_PANE" @agent_since 2>/dev/null)" = "$since" ] || exit 0
        d=$(turn_text "$tp")
        [ -n "$d" ] && tmux set -p -t "$TMUX_PANE" @agent_last "$d"
    ) </dev/null >/dev/null 2>&1 &
fi
exit 0
