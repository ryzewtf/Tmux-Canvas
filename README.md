# tmuxcanvas

tmuxcanvas shows every tmux session on your machine and on every host in `~/.ssh/config` as a live tile on one zoomable canvas, grouped in a frame per host.
A small Claude Code hook on each host colors each tile by agent status, so you can see which agent needs you.

It runs on Arch Linux (Wayland or X11). It never edits your `tmux.conf` or ssh config. By default each session takes its tile's shape: tmux sizes the window from the tile like from any other attached terminal, so whichever client you used last wins. Set `[session] fit_to_tile = false` to never resize sessions.

## Build

```sh
sudo pacman -S --needed rustup tmux openssh xdg-utils && rustup default stable && cargo build --release
```

Every host you want to see needs tmux 3.2 or newer.

## Install

```sh
cargo install --path crates/tc-app
```

This puts `tmuxcanvas` in `~/.cargo/bin`. On Hyprland, for example, to start it on a key and keep it on workspace 1:

```
bind = SUPER, T, exec, tmuxcanvas
windowrule = workspace 1 silent, class:tmuxcanvas
```

The background reacts to the sound this computer is playing if [`cava`](https://github.com/karlstav/cava) is installed (tested with 1.0). Without it, the background stays a dark grid and the app says so once at start.

## Logs

The default log level is `warn`. When stderr is not a terminal (started from a key bind or a launcher), the log also goes to `~/.local/state/tmuxcanvas/tmuxcanvas.log` (under `$XDG_STATE_HOME` if set), trimmed to its last 1 MiB at each start.
Set `RUST_LOG=info` for more.

## Run

```sh
target/release/tmuxcanvas
target/release/tmuxcanvas --config path/to/config.toml
```

Other flags:

- `--snapshot out.png`: render one frame to a PNG without opening a window, then exit.
- `--size WxH`: snapshot size, default `1600x1000`.
- `--wait N`: seconds to wait for sessions before the snapshot, default 3.
- `--version`: print the version.

Hosts are the `Host` entries in `~/.ssh/config` without wildcards, plus localhost. Aliases that log in as the same user on the same host and port share one tmux server, so only one of them is shown: the first one without a `RemoteCommand`, otherwise the first one listed.
The app uses your system `ssh`, so keys, the agent and ProxyJump work as usual.
A host that needs a password or 2FA gets a banner at the top of the canvas ("needs a password or 2FA") with a "Connect" button. It opens a login tile running ssh. Log in, then type `exit`: the connection stays warm, and the host's frame appears.

On Hyprland the window's app id is `tmuxcanvas`, so window rules can target it.

## Config

The config file is `$XDG_CONFIG_HOME/tmuxcanvas/config.toml`, or `~/.config/tmuxcanvas/config.toml`.
Every key is optional.
A missing file means all defaults.
A bad value falls back to its default, and the app prints a warning to stderr and the log as `tmuxcanvas: <warning>`. A broken file never stops the app.

The full schema, with the defaults:

```toml
[font]
terminal = "monospace"          # font family
# size = 16                     # optional, 6 to 48: text px at 100% zoom for a new default-size session.
#                               # Unset: the text size follows the tile size.

[theme]
# Colors are "#RRGGBB" or "#RRGGBBAA". Keys: void, grid, surface, line, text, muted, ink,
# raised, hover, edge, soft, faint, asking, running, working, done, error, term_bg,
# term_fg, and ansi (a list of 16 colors).
void = "#000000"
grid = "#101010"
surface = "#0A0A0A"
line = "#1F1F1F"
text = "#EDEDED"
muted = "#8A8A8A"
ink = "#000000"                 # text on a status-coloured fill
raised = "#141414"
hover = "#161616"
edge = "#2A2A2A"
soft = "#A8A8A8"
faint = "#6B6B6B"
asking = "#E8A93B"
running = "#A47CFF"
working = "#E6E6E6"
done = "#2FBF71"
error = "#E5484D"
term_bg = "#050505"
term_fg = "#D7DAE0"
ansi = [
  "#1A1C20", "#E5484D", "#2FBF71", "#E8A93B", "#4C8DFF", "#A47CFF", "#4CC9D9", "#C9CCD1",
  "#4A4F57", "#FF6B6F", "#5BD68F", "#F5C25F", "#7AA9FF", "#C0A3FF", "#7FDDE8", "#EDEDEF",
]

[keys]
modifier = "Ctrl+Alt"           # names joined with +: ctrl (or control), alt, shift, super (or logo, win)

[hosts]
exclude = []                    # ssh aliases to leave out: exact names, or a prefix ending in *, e.g. ["github.com", "aur.*"]

[session]
# new_command = "claude"        # optional: what a session the app creates runs; unset or empty: a plain shell
new_cols = 200                  # size of sessions the app creates, 20 to 1000
new_rows = 50                   # 5 to 500
fit_to_tile = true              # sessions take their tile's shape (same columns, rows to fill it);
                                # false: tiles never resize a session and letterbox it instead

[motion]
reduce_motion = false           # true makes every animation instant and still, and the background ignores sound

[ssh]
connect_timeout = 5             # seconds, 1 to 60

[gpu]
prefer = "low-power"            # or "high-performance" to use a laptop's discrete GPU
```

## Keys and mouse

"Modifier" is the app modifier, `Ctrl+Alt` unless you change `[keys] modifier`. It also works in full screen.
Plain `Ctrl+=` (or `Ctrl++`), `Ctrl+-` and `Ctrl+0` change the focused tile's text size, like a terminal app.
Every other key goes to the focused tile, including `F11`.

| Input | Does |
|---|---|
| Modifier + arrows | Focus the neighboring tile |
| Modifier + Enter | Zoom to the focused tile, or back out |
| Modifier + Shift + F | Full screen for the focused tile, or back |
| Modifier + `=` / `-` / `0` | Terminal text bigger / smaller / reset |
| Modifier + Shift + `=` / `-` | Zoom the canvas in / out |
| Modifier + W | Jump to the next tile that needs you, asking first, then agent exited: it opens the exact window and pane that is asking, focused. No keys are sent for you |
| Modifier + P | Pick a session by name to jump to |
| Modifier + M | Open the menu for the focused tile |
| Modifier + N | New session: pick a host |
| Modifier + F | Fit the current host's frame; press again to fit everything |
| Modifier + B | Show or hide the docks. They also show when the pointer reaches the bottom edge, when an agent starts asking, or when the canvas moves, and hide 3 s after the pointer leaves. Modifier + B hides open docks even under the pointer |
| Modifier + / | Show the shortcuts window (or click the "?" button, bottom-left) |
| Modifier + drag | Resize all tiles together |
| Ctrl+Shift+C / Ctrl+Shift+V | Copy the selection / paste into the focused tile |
| Ctrl+click on a link | Open it with `xdg-open` |
| Click a tile | Focus it |
| Drag inside a terminal | Select text; it goes to the clipboard on release (when tmux mouse mode is off) |
| Double-click / triple-click in a terminal | Select a word / a line |
| Double-click a title bar | Zoom to the tile |
| Double-click a session name | Rename the session |
| Drag a title bar | Reorder the tile in its frame; drag further to pull it out, drop it near its frame to snap back |
| Drag on empty canvas | Select tiles; resizing a selected tile resizes all selected tiles |
| Right-click | Menu: copy, paste, zoom, rename, new session, kill, install status hook |
| Wheel over the focused tile (or in full screen) | Scroll that session's tmux history |
| Wheel over any other tile or empty canvas, or a horizontal swipe | Pan the canvas |
| Ctrl+wheel anywhere, or a touchpad pinch (Wayland only) | Zoom at the pointer |
| Click a zoomed-out card or a toast | Fly to that tile and focus it (a toast for an asking pane opens that pane) |
| `×` on a tile's title bar | Hide the tile. It stays in its host's dock, dimmed, after a thin line; click it there to bring it back |
| `K` on a focused tile, or the menu | Kill the session |

Kill always asks first. Enter confirms and Esc cancels.

## Zoom

Two-finger pinch on a touchpad works on Wayland only.
Ctrl+wheel zooms at the pointer everywhere, on X11 and with a mouse.

## Troubleshooting

Set `TMUXCANVAS_NO_PINCH=1` to turn off the pinch listener if it causes trouble.

## Status hook

Each tile shows its agent status: asking, running a command, working, or done.
The status comes from a small shell script that Claude Code runs as a hook on the host.

- The script is `~/.claude/hooks/tmuxcanvas-status.sh` on the host. It is POSIX `sh`, needs no `jq`, and always exits 0.
- Claude Code passes the status to it. The script writes it, the current task and a timestamp as tmux options on its own pane.
- The app reads those options from its once-a-second tmux poll. The app also starts `tmuxcanvas-notes.sh` every 3 s; it only reads the "You should know" plugin's store file and sets `@agent_note`.
- A status only counts while the pane is running Claude Code (a process named `claude`, or a version number such as `2.1.341`).
- A session shows its most urgent pane: asking, then agent exited, running, working, done.
- A status changes only when a hook event arrives. Focusing a tile never changes it.

Hook events map to statuses like this:

| Claude Code event | Status |
|---|---|
| UserPromptSubmit, PostToolUse, SessionStart after auto-compact | Working |
| PreToolUse for Bash | Running a command |
| PreToolUse for AskUserQuestion, Notification for a permission prompt | Asking |
| Stop, or Notification for idle input (a turn ended with Esc sends no Stop) | Done |
| SessionStart for a new, resumed or cleared session, SessionEnd | Cleared (nothing to report until the first prompt) |

To install it:

1. Right-click a host's frame and pick "Install status hook".
2. The dialog shows the exact change to `~/.claude/settings.json` on that host. Review it.
3. Confirm. The app copies the script and writes the merged settings.

The first install saves the original as `~/.claude/settings.json.tmuxcanvas-bak` on that host. It is made once and never overwritten, so it keeps your file as it was before tmuxcanvas touched it.

The merge keeps your other hooks and settings. Installing twice changes nothing. If `settings.json` isn't valid JSON, the app refuses and writes nothing.

## Status accuracy

An agent that crashed or exited mid-turn shows **Agent exited**. Pressing Esc mid-turn leaves "working" until Claude's idle notice marks it done, about 60 s later.

## Toasts

A toast appears when a tile changes to asking, unless that tile is focused. It stays until you click,
close or focus it. Done shows on the tile's colour, without a toast.
Clicking a toast flies to the tile. For an asking pane it opens that exact pane.
Alerts are in-app only: there are no desktop notifications, window urgency hints or title counts.

## Copy and tmux

With tmux mouse mode on, select with the mouse as usual. tmux sends the text over OSC 52 and it lands in your clipboard, with no Shift needed.
With tmux mouse mode off, the app does its own selection and copies on release.

tmux's default `set-clipboard external` already sends tmux's own selections to the clipboard.
Add `set -g set-clipboard on` to your `tmux.conf` if you also want apps running inside tmux (for example vim or Claude Code) to copy to your clipboard.
If a host has `set-clipboard off`, the app shows a one-time hint.

## Restart and upgrade

The app saves the canvas between runs: each tile's place, size and hidden state, and the camera.
The file is `$XDG_STATE_HOME/tmuxcanvas/layout.toml`, or `~/.local/state/tmuxcanvas/layout.toml` when that variable is unset. A run started with `--local-socket NAME` uses `layout-NAME.toml` instead.
Tiles are matched by host and session name, not by tmux id, so a restarted tmux server with the same names puts each tile back in its place.
A session that ends while the app runs loses its saved place. If a tmux server stops or a host goes offline, its places are kept.
Hidden tiles stay hidden after a restart, but only for sessions that were there when the host connected. A session you create later is never hidden.
Focus, selection, full screen and text size are not saved.
If the saved camera shows no tiles once every host has answered, the app fits everything instead.
If the layout file is broken, the app renames it to `layout.toml.bad`, starts with the default layout and prints a warning. To reset the layout, delete the file while the app is closed.
Your tmux sessions are untouched by quitting or restarting the app.
Replacing the binary while the app runs is safe: the running copy keeps working, and you start the new one when you like.

## Performance check

The canvas redraws 10 times a second when nothing else moves, and 30 times a second while the background shows sound.
`scripts/perf.sh` starts a private tmux server with 20 busy sessions, runs the release build against it for 60 s, and reports memory and CPU against the targets (150 MB RSS, about 3 % of one core).
Keep the window visible while it runs.
